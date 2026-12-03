// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the explorations of the store share: a store with both tiers and
//! a log on simulated drives, an origin of two objects, and a driver's
//! hands, which fetch blocks, ask for them, and judge what they get.

use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::{BufId, Completions, Io, Limits};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::digest::{Digest, Digester};
use longshore_common::sim::{DiskConfig, Faults, SimIo};
use longshore_s3_cache::store::{
    Clock, DiskState, Fate, MemoryVictim, Path, Placement, Store, StoreConfig, StoreSizes, Version,
    BLOCK_MIN,
};

const WHOLE: usize = BLOCK_MIN as usize;
pub const KEYS: [&[u8]; 2] = [b"a", b"b"];

/// CLOCK, but every memory victim goes to disk, read or not: the tier
/// is small, and everything in it is to meet the drives.
pub struct Eager(Clock);

impl Placement for Eager {
    fn on_memory_hit(&mut self, chunk: u32) {
        self.0.on_memory_hit(chunk);
    }

    fn on_memory_admit(&mut self, chunk: u32) {
        self.0.on_memory_admit(chunk);
    }

    fn on_memory_leave(&mut self, chunk: u32) {
        self.0.on_memory_leave(chunk);
    }

    fn memory_victims(&mut self, out: &mut [MemoryVictim]) -> usize {
        let named = self.0.memory_victims(out);
        for victim in &mut out[..named] {
            *victim = MemoryVictim::new(victim.chunk(), Fate::Demote);
        }
        named
    }

    fn memory_to_save(&mut self, out: &mut [u32]) -> usize {
        self.0.memory_to_save(out)
    }

    fn on_disk_hit(&mut self, chunk: u32) -> bool {
        self.0.on_disk_hit(chunk)
    }

    fn on_disk_admit(&mut self, chunk: u32) {
        self.0.on_disk_admit(chunk);
    }

    fn on_disk_leave(&mut self, chunk: u32) {
        self.0.on_disk_leave(chunk);
    }

    fn disk_victims(&mut self, out: &mut [u32]) -> usize {
        self.0.disk_victims(out)
    }
}

impl Digest for Eager {
    fn digest(&self, d: &mut Digester) {
        self.0.digest(d);
    }
}

/// The byte every byte of a block of object `key` at ETag `etag` is.
fn byte(key: usize, etag: u8, block: u32) -> u8 {
    (key * 7 + usize::from(etag) * 31 + block as usize * 3 + 1) as u8
}

/// A read of the disk tier in flight: the chunk, and the block it is to
/// hold.
#[derive(Clone, Copy, Hash)]
pub struct Reading {
    chunk: Extent,
    key: usize,
    etag: u8,
    block: u32,
    /// Started by a check, with nothing else in flight: it must end
    /// well.
    last: bool,
}

/// How a request for a block went, or the reads that an event ended.
#[derive(Clone, Copy, Default)]
pub struct Got {
    /// Blocks that came with their bytes; those of a check among them.
    pub good: u32,
    pub good_last: u32,
    /// A block came with bytes that are not its own.
    pub wrong: bool,
    /// A read a check started ended with no block.
    pub lost: bool,
}

/// What a check does next.
pub enum Checked {
    /// Something is in flight: the check waits.
    Wait,
    /// It asked for block `block` of object `key`, or passed it by: the
    /// next to ask for, and how the asking went.
    Next(usize, u32, Got),
    /// Every block of every object was asked for.
    Done,
}

/// The store, its backend, and what the origin says.
pub struct Stage {
    pub io: SimIo,
    pub limits: Limits,
    pub config: StoreConfig,
    /// The chunks of each tier, as the policy counts them.
    pub chunks: (u32, u32),
    pub store: Store<Eager>,
    pub x: Extents,
    pub out: Completions,
    /// What the origin says of each object: the number of its ETag, 0 for
    /// none, and how many blocks it has.
    pub truth: [(u8, u32); 2],
    pub reading: Vec<Reading>,
}

impl Stage {
    /// A store of `sizes` whose policy counts `chunks` chunks in memory
    /// and on disk, on a backend that asks `chooser` and has `faults`.
    pub fn new(chooser: Chooser, faults: Faults, sizes: StoreSizes, chunks: (u32, u32)) -> Stage {
        // A log renamed over is kept until its directory is synced: a
        // store that rewrites its log needs a file for each rewrite.
        let files = if sizes == sizes.with_log_most(0) {
            4
        } else {
            12
        };
        let before = Limits::BASE.with_small_buffer_size(1024);
        let (limits, config) = StoreConfig::plan(before, sizes).expect("a plan");
        let mut io = SimIo::with_chooser(limits, 1, faults, chooser);
        io.setup_disk(
            DiskConfig::BASE
                .with_max_files(files)
                .with_max_dirs(1)
                .with_max_bytes_per_file(256 << 10)
                .with_max_name_len(32)
                .with_sector_size(4096),
        );
        let policy = Eager(Clock::with_disk(chunks.0, chunks.1));
        Stage {
            io,
            limits,
            config,
            chunks,
            store: Store::with_policy(config, &limits, policy),
            x: config.extents(&limits),
            out: Completions::new(32),
            truth: [(0, 0); 2],
            reading: Vec::new(),
        }
    }

    /// The process is gone: a store as a new one builds it, which holds
    /// nothing and has nothing in flight.
    pub fn fresh(&mut self) {
        let policy = Eager(Clock::with_disk(self.chunks.0, self.chunks.1));
        self.store = Store::with_policy(self.config, &self.limits, policy);
        self.x = self.config.extents(&self.limits);
        self.reading.clear();
    }

    /// Whether no read the driver started is in flight.
    pub fn quiet(&self) -> bool {
        self.reading.is_empty()
    }

    /// The version of object `key` as the origin describes it now: the
    /// store learns it first if it knows another, or none.
    pub fn version(&mut self, key: usize) -> Option<Version> {
        let (etag, blocks) = self.truth[key];
        if etag == 0 {
            return None;
        }
        let path = Path::new(0, KEYS[key]);
        let size = u64::from(blocks) * u64::from(BLOCK_MIN);
        self.store.learn(&mut self.x, path, (&[etag], size), 0).ok()
    }

    /// Whether `chunk` holds the block of `key` at `etag` of that number.
    fn holds(&mut self, chunk: Extent, (key, etag, block): (usize, u8, u32)) -> bool {
        let want = byte(key, etag, block);
        self.io.buf(chunk.buf())[..WHOLE].iter().all(|b| *b == want)
    }

    /// Fetch a block of an object as the origin describes it now, if the
    /// store has it not.
    pub fn fill(&mut self, key: usize, block: u32) {
        let Some(version) = self.version(key) else {
            return;
        };
        if let Some(chunk) = self.store.find(&mut self.x, version, block) {
            let _: bool = self.store.release(&mut self.x, chunk);
            return;
        }
        let Some(chunk) = self.store.take(&mut self.x) else {
            return;
        };
        let etag = self.truth[key].0;
        self.io.buf(chunk.buf())[..WHOLE].fill(byte(key, etag, block));
        let path = Path::new(0, KEYS[key]);
        let _: Option<()> = self
            .store
            .insert(&mut self.x, path, (version, block), chunk)
            .ok();
        let _: bool = self.store.release(&mut self.x, chunk);
    }

    /// Ask for a block of an object as the origin describes it now.
    pub fn look(&mut self, key: usize, block: u32) -> Got {
        let Some(version) = self.version(key) else {
            return Got::default();
        };
        let etag = self.truth[key].0;
        self.ask(version, (key, etag, block), false)
    }

    /// Ask for a block the store has at `version`: from memory, or with
    /// a read from disk, whose end [`Stage::ended`] judges.
    fn ask(&mut self, version: Version, of: (usize, u8, u32), last: bool) -> Got {
        let (key, etag, block) = of;
        let mut got = Got::default();
        if let Some(chunk) = self.store.find(&mut self.x, version, block) {
            got.wrong = !self.holds(chunk, of);
            (got.good, got.good_last) = (1, u32::from(last));
            let _: bool = self.store.release(&mut self.x, chunk);
        } else if let Ok(chunk) = self.store.read(&mut self.io, &mut self.x, version, block) {
            self.reading.push(Reading {
                chunk,
                key,
                etag,
                block,
                last,
            });
        }
        got
    }

    /// One step of a check: ask for block `block` of object `key` as the
    /// store knows it, when nothing else is in flight, so that what it
    /// names must be there. Not as the origin describes the object now: a
    /// store that starts may know it as it was, and what it knows it must
    /// have.
    pub fn check(&mut self, key: usize, block: u32) -> Checked {
        let opening = self.store.disk_state() == DiskState::Opening;
        if opening || !self.store.at_rest() || !self.reading.is_empty() {
            return Checked::Wait;
        }
        if key == KEYS.len() {
            return Checked::Done;
        }
        let known = self.store.known(Path::new(0, KEYS[key]));
        let Some((version, etag, size)) = known.map(|k| (k.version(), k.etag()[0], k.size()))
        else {
            return Checked::Next(key + 1, 0, Got::default());
        };
        if u64::from(block) * u64::from(BLOCK_MIN) >= size {
            return Checked::Next(key + 1, 0, Got::default());
        }
        let got = self.ask(version, (key, etag, block), true);
        Checked::Next(key, block + 1, got)
    }

    /// A read into `chunk` ended, well or not: each request that waited
    /// for it has its block, or the tier said it has none.
    pub fn ended(&mut self, chunk: Extent, ok: bool) -> Got {
        let mut got = Got::default();
        let mut k = 0;
        while k < self.reading.len() {
            let r = self.reading[k];
            if r.chunk != chunk {
                k += 1;
                continue;
            }
            let _: Reading = self.reading.remove(k);
            if ok {
                got.wrong |= !self.holds(chunk, (r.key, r.etag, r.block));
                got.good += 1;
                got.good_last += u32::from(r.last);
            } else {
                got.lost |= r.last;
            }
            let _: bool = self.store.release(&mut self.x, chunk);
        }
        got
    }

    /// Whether the store's books agree, the chunks the driver holds
    /// counted.
    pub fn audit(&self) -> bool {
        let held: Vec<Extent> = self.reading.iter().map(|r| r.chunk).collect();
        self.store.audit(&self.x, &held).is_ok()
    }

    /// One tick of the backend, its completions handed to the store.
    /// `Err` if the backend can go no further; else whether every
    /// completion was the store's.
    pub fn tick(&mut self) -> Result<bool, ()> {
        self.io.tick(true, &mut self.out).map_err(|_| ())?;
        let mut owned = true;
        while let Some(c) = self.out.pop() {
            owned &= self.store.on_completion(&mut self.io, &mut self.x, c);
        }
        Ok(owned)
    }

    /// All of the stage that can change what a run does next.
    pub fn digest(&self, d: &mut Digester) {
        let dead: Vec<BufId> = self.store.dead_buffers().collect();
        self.io.digest_except(&dead, d);
        self.store.digest(d);
        for (buf, from, to) in self.store.live_spans() {
            d.add(&(buf, from, to));
            d.add_contents(&self.io.peek(buf)[from as usize..to as usize]);
        }
        d.add(&self.x);
        d.add(&self.truth);
        d.add(&self.reading);
    }
}
