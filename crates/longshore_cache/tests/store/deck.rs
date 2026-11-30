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
use longshore_cache::store::{Clock, Placement, StoreError, StoreEvent, StoreSizes, Version};
use longshore_common::io::extents::Extent;
use longshore_common::io::{Completions, Io};
use longshore_common::sim::{DiskConfig, Faults, SimIo};

/// Where the disk tier's tokens start.
pub const TOKENS: u64 = 1 << 40;
/// Reads and writes a deck's tier has in flight at most.
pub const READS: u32 = 4;
pub const WRITES: u32 = 2;
/// The sector of the simulated drives.
pub const SECTOR: u32 = 4096;

pub struct Deck<P: Placement = Clock> {
    pub s: Shelf<P>,
    pub io: SimIo,
    /// Every event the tier reported, in order.
    pub events: Vec<StoreEvent>,
    /// Whether a step takes the tier's events.
    pub take_events: bool,
    pub out: Completions,
    pub drives: u32,
}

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
    let seed = version.get() * 1_000_003 + u64::from(block);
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
    format!("drive{drive}.cache")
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
                .with_max_files(8)
                .with_max_dirs(2)
                .with_max_bytes_per_file(4 << 20)
                .with_max_name_len(64)
                .with_read_error_sectors(8)
                .with_sector_size(SECTOR),
        );
        Deck {
            drives: s.store.config().drives(),
            s,
            io,
            events: Vec::new(),
            take_events: true,
            out: Completions::new(64),
        }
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
        assert_eq!(self.take(), [StoreEvent::DiskReady]);
    }

    /// Ask for the cache files to be opened: one a drive.
    pub fn start_open(&mut self) -> Result<(), StoreError> {
        let paths: Vec<String> = (0..self.drives).map(path).collect();
        let names: Vec<&str> = paths.iter().map(String::as_str).collect();
        let opened = self.s.store.open_disk(&mut self.io, &names);
        self.s.audit();
        opened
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
        if self.io.tick(true, &mut self.out).is_err() {
            return false;
        }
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
            assert!(self.step(), "the simulator can go no further");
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
                StoreEvent::Read { .. } | StoreEvent::DiskReady | StoreEvent::DiskOff { .. } => {
                    None
                }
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
