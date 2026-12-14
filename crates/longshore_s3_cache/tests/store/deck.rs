// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A store with a disk tier on the simulator: a shelf, the backend its
//! cache files are on, and the events the tier reports. Blocks are filled
//! with bytes that say which block they are, so that a block read back is
//! known to be the one that was kept.

use crate::scripted::Scripted;
use crate::shelf::{self, Shelf, BLOCK};
use longshore_common::io::extents::Extent;
use longshore_common::io::{Completions, FileSlot, Io, Op, OpenFlags, Token};
use longshore_common::sim::{DiskConfig, Faults, SimIo};
use longshore_s3_cache::store::{
    Clock, DiskFiles, Placement, StoreError, StoreEvent, StoreSizes, Version,
};

/// Where the disk tier's tokens start.
pub const TOKENS: u64 = 1 << 40;
/// Reads and writes a deck's tier has in flight at most.
pub const READS: u32 = 4;
pub const WRITES: u32 = 2;
/// The sector of the simulated drives.
pub const SECTOR: u32 = 4096;
/// Bytes at the start of a cache file before its first chunk: a sector,
/// which says whose file it is.
pub const HEAD: u32 = SECTOR;

pub struct Deck<P: Placement = Clock> {
    pub s: Shelf<P>,
    pub io: SimIo,
    /// Every event the tier reported, in order.
    pub events: Vec<StoreEvent>,
    /// Whether a step takes the tier's events.
    pub take_events: bool,
    pub out: Completions,
    /// Which boot of the machine this is, and which start of the program:
    /// what a tier that keeps a log is told.
    pub boot: [u8; 16],
    pub run: [u8; 16],
    /// The cache files, one a drive, and the log of a tier that keeps
    /// one.
    pub names: Vec<String>,
    pub log: String,
    /// Ticks the deck may still take: a test that kills the process
    /// part of the way through gives it only so many.
    pub ticks: usize,
    /// Ticks it has taken: no test needs more than a few thousand, and a
    /// store that never comes to rest fails its test here.
    pub steps: usize,
}

/// The log of a deck whose tier keeps one.
pub const LOG: &str = "/tier.log";

/// A store of `memory` chunks and `paths` objects with a disk tier of
/// `disk` chunks over `drives` files.
pub fn sizes(memory: u32, paths: u32, (disk, drives): (u32, u32)) -> StoreSizes {
    shelf::sizes(memory, paths)
        .with_disk(disk, drives)
        .with_disk_ops(READS, WRITES)
        .with_token_base(TOKENS)
}

/// The bytes of block `block` of `version`: no two blocks have the same,
/// and no two sectors of a block. A run of bytes that says which block,
/// repeated, with each sector's number at its start.
pub fn pattern(version: Version, block: u32, len: usize) -> Vec<u8> {
    bytes_of(version.get() * 1_000_003 + u64::from(block), len)
}

/// `len` bytes from `seed`: no two seeds give the same, and no two
/// sectors are the same.
pub fn bytes_of(seed: u64, len: usize) -> Vec<u8> {
    let unit: Vec<u8> = (0..256u64)
        .map(|i| ((seed + i).wrapping_mul(0x9e37_79b9) >> 13) as u8)
        .collect();
    let mut bytes = unit.repeat(len.div_ceil(256));
    bytes.truncate(len);
    for (sector, at) in (0..len).step_by(SECTOR as usize).enumerate() {
        bytes[at] = unit[sector % 256] ^ 0x5a;
    }
    bytes
}

/// The cache file of `drive`.
pub fn path(drive: u32) -> String {
    format!("/drive{drive}.cache")
}

impl Deck<Clock> {
    /// A deck with the default policy, its disk tier ready.
    pub fn new(memory: u32, disk: (u32, u32)) -> Deck<Clock> {
        let sizes = sizes(memory, 8, disk);
        let policy = Clock::with_disk(memory, disk.0);
        let mut deck = Deck::closed(sizes, policy, 1);
        deck.open();
        deck
    }
}

impl<P: Placement> Deck<P> {
    /// A deck of `sizes` with `policy`, its cache files not yet opened,
    /// on a simulator of `seed`.
    pub fn closed(sizes: StoreSizes, policy: P, seed: u64) -> Deck<P> {
        let s = Shelf::of(sizes, policy);
        let mut io = SimIo::new(s.limits, seed, Faults::NONE);
        io.setup_disk(
            DiskConfig::BASE
                // A file renamed over is kept until its directory is
                // synced, which a log's never is: one a rewrite.
                .with_max_files(64)
                .with_max_dirs(2)
                .with_max_bytes_per_file(4 << 20)
                .with_max_name_len(64)
                // What is written and not synced, a power loss may lose.
                .with_write_log_entries(256)
                .with_write_log_bytes(2 << 20)
                .with_read_error_sectors(8)
                .with_sector_size(SECTOR),
        );
        Deck::on(io, s, 1)
    }

    /// A deck of the store of `s` on the backend `io`, as the program's
    /// start number `run` in the machine's first boot.
    pub fn on(io: SimIo, s: Shelf<P>, run: u8) -> Deck<P> {
        let drives = s.store.config().drives();
        Deck {
            s,
            io,
            events: Vec::new(),
            take_events: true,
            out: Completions::new(64),
            boot: [0xb0; 16],
            run: [run; 16],
            names: (0..drives).map(path).collect(),
            log: LOG.to_string(),
            ticks: usize::MAX,
            steps: 0,
        }
    }

    /// The process is killed, and started again with a store of `sizes`
    /// and `policy` on the same drives: the deck of that start, its
    /// cache files not yet opened.
    pub fn killed(mut self, sizes: StoreSizes, policy: P) -> Deck<P> {
        self.io.process_exit();
        let mut next = Deck::on(self.io, Shelf::of(sizes, policy), self.run[0] + 1);
        next.boot = self.boot;
        next
    }

    /// A deck of `sizes` with `policy`, its disk tier ready.
    pub fn ready(sizes: StoreSizes, policy: P) -> Deck<P> {
        let mut deck = Deck::closed(sizes, policy, 1);
        deck.open();
        deck
    }

    /// Open the cache files, and run until the tier says it is ready.
    pub fn open(&mut self) {
        self.start_open().unwrap();
        self.settle();
        if self.ticks > 0 {
            assert_eq!(self.take(), [StoreEvent::DiskReady]);
        }
    }

    /// Ask for the cache files to be opened: one a drive.
    pub fn start_open(&mut self) -> Result<(), StoreError> {
        let names: Vec<&str> = self.names.iter().map(String::as_str).collect();
        let mut files = DiskFiles::new(&names);
        if self.s.store.config().log() {
            files = files.with_log(&self.log, self.boot, self.run);
        }
        let opened = self.s.store.open_disk(&mut self.io, &mut self.s.x, &files);
        self.s.audit();
        opened
    }

    /// Begin a planned stop.
    pub fn save(&mut self) -> Result<(), StoreError> {
        let begun = self.s.store.save(&mut self.io, &mut self.s.x);
        self.s.audit();
        begun
    }

    /// The machine loses power, and the program starts again in the boot
    /// that follows with a store of `sizes` and `policy`: the deck of
    /// that start, its cache files not yet opened.
    pub fn rebooted(mut self, sizes: StoreSizes, policy: P) -> Deck<P> {
        self.io.power_loss();
        let mut next = Deck::on(self.io, Shelf::of(sizes, policy), self.run[0] + 1);
        next.boot = self.boot;
        next.boot[0] += 1;
        next
    }

    /// The events since the last look.
    pub fn take(&mut self) -> Vec<StoreEvent> {
        std::mem::take(&mut self.events)
    }

    /// Let the store start what waits, take its events, check its books.
    pub fn poll(&mut self) {
        self.s.store.poll(&mut self.io, &mut self.s.x);
        while self.take_events {
            match self.s.store.next_event() {
                Some(event) => self.events.push(event),
                None => break,
            }
        }
        self.s.audit();
    }

    /// One tick, its completions handed to the store, then a poll.
    /// `false` when the simulator can go no further.
    pub fn step(&mut self) -> bool {
        if self.ticks == 0 || self.io.tick(true, &mut self.out).is_err() {
            return false;
        }
        (self.ticks, self.steps) = (self.ticks - 1, self.steps + 1);
        assert!(self.steps < 20_000, "a store that never comes to rest");
        while let Some(c) = self.out.pop() {
            let taken = self.s.store.on_completion(&mut self.io, &mut self.s.x, c);
            assert!(taken, "a completion that is not the store's");
            self.s.audit();
        }
        self.poll();
        true
    }

    /// Run until the tier has nothing in flight and nothing waiting.
    pub fn settle(&mut self) {
        self.poll();
        let mut steps = 0;
        while !self.s.store.at_rest() {
            if !self.step() {
                assert_eq!(self.ticks, 0, "the simulator can go no further");
                return;
            }
            steps += 1;
            assert!(steps < 10_000, "a tier that never comes to rest");
        }
    }

    /// Fetch block `block` of `version` of `key` into a chunk, with the
    /// bytes of [`pattern`], and keep it: the chunk it went into.
    pub fn fill(&mut self, key: &str, version: Version, block: u32) -> Result<Extent, StoreError> {
        let chunk = self.s.take().ok_or(StoreError::Full)?;
        let bytes = pattern(version, block, BLOCK as usize);
        self.io.buf(chunk.buf())[..BLOCK as usize].copy_from_slice(&bytes);
        let kept = self.s.insert(key, version, block, chunk);
        let _: bool = self.s.release(chunk);
        kept.map(|()| chunk)
    }

    /// As [`Deck::fill`], for a block that must be kept.
    pub fn keep(&mut self, key: &str, version: Version, block: u32) -> Extent {
        match self.fill(key, version, block) {
            Ok(chunk) => chunk,
            Err(why) => panic!("block {block} of {key} was not kept: {why:?}"),
        }
    }

    /// Start a read of block `block` of `version` from disk: the chunk it
    /// reads into, held by the test.
    pub fn read(&mut self, version: Version, block: u32) -> Result<Extent, StoreError> {
        let chunk = self
            .s
            .store
            .read(&mut self.io, &mut self.s.x, version, block);
        self.s.held.extend(chunk.iter().copied());
        self.s.audit();
        chunk
    }

    /// Whether `chunk` holds the first `len` bytes of block `block` of
    /// `version`.
    pub fn holds(&mut self, chunk: Extent, version: Version, block: u32, len: usize) -> bool {
        self.io.buf(chunk.buf())[..len] == pattern(version, block, len)[..]
    }

    /// Read block `block` of `version` back from disk and run until the
    /// read has ended: the chunk, held by the test, and whether the tier
    /// said its bytes are the block's.
    pub fn read_back(&mut self, version: Version, block: u32) -> (Extent, bool) {
        let chunk = self.read(version, block).unwrap();
        self.settle();
        let ended: Vec<bool> = self
            .take()
            .iter()
            .filter_map(|event| match event {
                StoreEvent::Read { chunk: of, ok } if *of == chunk => Some(*ok),
                StoreEvent::Read { .. }
                | StoreEvent::DiskReady
                | StoreEvent::DiskOff { .. }
                | StoreEvent::DiskReadOnly { .. }
                | StoreEvent::Saved { .. } => None,
            })
            .collect();
        assert_eq!(ended.len(), 1, "one event a read");
        (chunk, ended[0])
    }
}

impl Deck<Scripted> {
    /// Name the chunk of `block` of `version` a victim and take every
    /// free chunk, so that the policy is asked and the block sent on its
    /// way to disk; then run until the tier rests, and let the chunks go.
    pub fn demote(&mut self, version: Version, block: u32) {
        let chunk = self.s.find(version, block).unwrap();
        assert!(!self.s.release(chunk));
        self.s.store.policy_mut().next = vec![self.s.number(chunk)];
        let mut spare = Vec::new();
        while let Some(taken) = self.s.take() {
            spare.push(taken);
        }
        self.settle();
        for taken in spare {
            assert!(self.s.release(taken));
        }
    }
}

impl<P: Placement> Deck<P> {
    /// Write `bytes` into the file at `path` at `at`, as nothing of the
    /// store's does: for a test that damages a file between two starts.
    /// The process must not be running: every file slot is free.
    pub fn scribble(&mut self, path: &str, at: u64, bytes: &[u8]) {
        let (name, data) = (self.s.limits.small(0), self.s.limits.small(1));
        self.io.buf(name)[..path.len()].copy_from_slice(path.as_bytes());
        self.io.buf(name)[path.len()] = 0;
        self.io.buf(data)[..bytes.len()].copy_from_slice(bytes);
        let slot = FileSlot::new(0);
        self.raw(Op::FileOpen {
            slot,
            path_buf: name,
            path_off: 0,
            path_len: path.len() as u32 + 1,
            flags: OpenFlags::NONE.with_write(true),
        });
        self.raw(Op::FileWrite {
            slot,
            buf: data,
            off: 0,
            len: bytes.len() as u32,
            file_off: at,
        });
        // Synced, so that a power loss keeps it as written: what a test
        // writes stands for what was on the disk, not for a write the
        // power may take back.
        self.raw(Op::FileSync {
            slot,
            datasync: true,
        });
        self.raw(Op::FileClose { slot });
    }

    /// One operation of the test's own, run to its end.
    fn raw(&mut self, op: Op) {
        self.io.submit(Token::new(u64::MAX - 1), op).unwrap();
        self.io.tick(true, &mut self.out).unwrap();
        let done = self.out.pop().unwrap();
        assert!(done.result() >= 0, "{op:?}: {}", done.result());
    }
}
