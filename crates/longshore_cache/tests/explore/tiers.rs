// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The store explored: its index and both tiers with a log, on simulated
//! drives, under every order of completions and with the process killed
//! at any point and started again on the same files.
//!
//! The driver plays the cache: it learns objects as an origin describes
//! them, fetches blocks, asks for them again, and sees objects change and
//! go. Whether it does its next thing or the backend completes its next
//! operation is asked of the chooser at every step, so that what the
//! driver does meets every state of the reads and writes in flight.

use crate::explore::{Bounds, Scenario, Seen, Stepped};
use longshore_cache::store::{
    Clock, DiskFiles, DiskState, Fate, MemoryVictim, Path, Placement, Store, StoreConfig,
    StoreEvent, StoreSizes, Version, BLOCK_MIN,
};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::{BufId, Completions, Io, Limits};
use longshore_common::sim::choose::{Chooser, Fault, Kind};
use longshore_common::sim::digest::{Digest, Digester};
use longshore_common::sim::{DiskConfig, Faults, SimIo};

pub const BYTES: &str =
    "a block found in memory or read from disk holds the bytes of the object it was asked for";
pub const BOOKS: &str = "the store's books agree at every quiet point";
pub const TRUE: &str =
    "after a start and at the end, with nothing else in flight, every block the store names is there";
pub const OWNED: &str = "every completion is the store's";
pub const MOVING: &str = "the tier is never off, and the simulator never stuck, before the end";
const INVARIANTS: [&str; 5] = [BYTES, BOOKS, TRUE, OWNED, MOVING];

const CASES: [&str; 4] = [
    "a block read back from disk",
    "the process killed with a read, a write or an append in flight",
    "a start that takes blocks back from the log",
    "an object that changes with work in flight",
];

const WHOLE: usize = BLOCK_MIN as usize;
const KEYS: [&[u8]; 2] = [b"a", b"b"];
const DRIVE: &str = "drive.cache";
const LOG: &str = "tier.log";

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

/// One thing the driver does.
#[derive(Clone, Copy)]
enum Act {
    /// The origin says the object is so many blocks at this ETag.
    Learn(usize, u8, u32),
    /// Fetch a block, if it is not cached.
    Fill(usize, u32),
    /// Ask for a block: from memory, or from disk.
    Look(usize, u32),
    Forget(usize),
}

/// A run that sends blocks to disk, reads them back, and changes and
/// forgets objects while that is in flight.
const RUN: [Act; 12] = [
    Act::Learn(0, 1, 2),
    Act::Fill(0, 0),
    Act::Fill(0, 1),
    Act::Learn(1, 1, 1),
    Act::Fill(1, 0),
    Act::Look(0, 0),
    Act::Learn(0, 2, 1),
    Act::Fill(0, 0),
    Act::Look(1, 0),
    Act::Look(0, 0),
    Act::Forget(1),
    Act::Look(0, 0),
];

/// Two chunks in memory, two on one drive, two objects, and a log.
fn sizes() -> StoreSizes {
    StoreSizes::new(2, 2)
        .with_block(BLOCK_MIN)
        .with_key_max(8)
        .with_disk(2, 1)
        .with_disk_ops(2, 2)
        .with_log()
        .with_token_base(1 << 40)
}

/// The byte every byte of a block of object `key` at ETag `etag` is.
fn byte(key: usize, etag: u8, block: u32) -> u8 {
    (key * 7 + usize::from(etag) * 31 + block as usize * 3 + 1) as u8
}

/// A read of the disk tier in flight: the chunk, and the block it is to
/// hold.
#[derive(Clone, Copy, Hash)]
struct Reading {
    chunk: Extent,
    key: usize,
    etag: u8,
    block: u32,
    /// Started by a check, with nothing else in flight: it must end
    /// well.
    last: bool,
}

/// What the driver is doing.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Phase {
    /// The acts of [`RUN`], from this one.
    Acts(usize),
    /// After a start, and at the end: every block of every object the
    /// store knows asked for, from this key and block, each when nothing
    /// else is in flight.
    Check(usize, u32),
    Done,
}

/// One run: the store, its backend, and the driver's books.
pub struct World {
    io: SimIo,
    limits: Limits,
    config: StoreConfig,
    store: Store<Eager>,
    x: Extents,
    out: Completions,
    /// What the origin says of each object: the number of its ETag, 0 for
    /// none, and how many blocks it has.
    truth: [(u8, u32); 2],
    reading: Vec<Reading>,
    phase: Phase,
    /// What the driver goes on with when a check is done.
    after: Phase,
    kills: u8,
    broken: [bool; 5],
    cases: u8,
}

impl World {
    fn new(chooser: Chooser, faults: Faults) -> World {
        let before = Limits::BASE.with_small_buffer_size(1024);
        let (limits, config) = StoreConfig::plan(before, sizes()).expect("a plan");
        let mut io = SimIo::with_chooser(limits, 1, faults, chooser);
        io.setup_disk(
            DiskConfig::BASE
                .with_max_files(4)
                .with_max_dirs(1)
                .with_max_bytes_per_file(256 << 10)
                .with_max_name_len(32)
                .with_sector_size(4096),
        );
        let mut world = World {
            io,
            limits,
            config,
            store: Store::with_policy(config, &limits, Eager(Clock::with_disk(4, 2))),
            x: config.extents(&limits),
            out: Completions::new(32),
            truth: [(0, 0); 2],
            reading: Vec::new(),
            phase: Phase::Acts(0),
            after: Phase::Done,
            kills: 0,
            broken: [false; 5],
            cases: 0,
        };
        world.open();
        world
    }

    /// Open the cache files and the log, as the program's start number
    /// `kills + 1` in the machine's one boot.
    fn open(&mut self) {
        let files = DiskFiles::new(&[DRIVE]).with_log(LOG, [0xb0; 16], [self.kills + 1; 16]);
        if self
            .store
            .open_disk(&mut self.io, &mut self.x, &files)
            .is_err()
        {
            self.broken[4] = true;
        }
    }

    /// The process is killed, and started again on the same files.
    fn kill(&mut self) {
        if !self.store.at_rest() && self.store.disk_state() == DiskState::Ready {
            self.cases |= 1 << 1;
        }
        self.io.process_exit();
        self.kills += 1;
        let policy = Eager(Clock::with_disk(4, 2));
        self.store = Store::with_policy(self.config, &self.limits, policy);
        self.x = self.config.extents(&self.limits);
        self.reading.clear();
        // The start that follows first asks for all its log gave it, and
        // then goes on where the driver was.
        if !matches!(self.phase, Phase::Check(..)) {
            self.after = self.phase;
        }
        self.phase = Phase::Check(0, 0);
        self.open();
    }

    /// The version of object `key` as the origin describes it now: the
    /// store learns it first if it knows another, or none.
    fn version(&mut self, key: usize) -> Option<Version> {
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

    fn fill(&mut self, key: usize, block: u32) {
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
    fn look(&mut self, key: usize, block: u32) {
        let Some(version) = self.version(key) else {
            return;
        };
        let etag = self.truth[key].0;
        if let Some(chunk) = self.store.find(&mut self.x, version, block) {
            if !self.holds(chunk, (key, etag, block)) {
                self.broken[0] = true;
            }
            let _: bool = self.store.release(&mut self.x, chunk);
            return;
        }
        let Ok(chunk) = self.store.read(&mut self.io, &mut self.x, version, block) else {
            return;
        };
        self.reading.push(Reading {
            chunk,
            key,
            etag,
            block,
            last: false,
        });
    }

    /// The next thing the driver does.
    fn act(&mut self) {
        match self.phase {
            Phase::Acts(next) => {
                match RUN[next] {
                    Act::Learn(key, etag, blocks) => {
                        if self.truth[key].0 != 0 && !self.store.at_rest() {
                            self.cases |= 1 << 3;
                        }
                        self.truth[key] = (etag, blocks);
                        let _: Option<Version> = self.version(key);
                    }
                    Act::Fill(key, block) => self.fill(key, block),
                    Act::Look(key, block) => self.look(key, block),
                    Act::Forget(key) => {
                        self.truth[key] = (0, 0);
                        let _: bool = self.store.forget(&mut self.x, Path::new(0, KEYS[key]));
                    }
                }
                let after = next + 1;
                if after < RUN.len() {
                    self.phase = Phase::Acts(after);
                } else {
                    (self.phase, self.after) = (Phase::Check(0, 0), Phase::Done);
                }
            }
            Phase::Check(key, block) => self.check(key, block),
            Phase::Done => {}
        }
    }

    /// Ask for block `block` of object `key` as the store knows it, when
    /// nothing else is in flight: what it names is there. Not as the
    /// origin describes the object now: a store that starts may know it
    /// as it was, and what it knows it must have.
    fn check(&mut self, key: usize, block: u32) {
        let opening = self.store.disk_state() == DiskState::Opening;
        if opening || !self.store.at_rest() || !self.reading.is_empty() {
            return;
        }
        if key == KEYS.len() {
            self.phase = self.after;
            return;
        }
        let known = self.store.known(Path::new(0, KEYS[key]));
        let Some((version, etag, size)) = known.map(|k| (k.version(), k.etag()[0], k.size()))
        else {
            self.phase = Phase::Check(key + 1, 0);
            return;
        };
        if u64::from(block) * u64::from(BLOCK_MIN) >= size {
            self.phase = Phase::Check(key + 1, 0);
            return;
        }
        self.phase = Phase::Check(key, block + 1);
        if let Some(chunk) = self.store.find(&mut self.x, version, block) {
            if !self.holds(chunk, (key, etag, block)) {
                self.broken[0] = true;
            }
            let _: bool = self.store.release(&mut self.x, chunk);
        } else if let Ok(chunk) = self.store.read(&mut self.io, &mut self.x, version, block) {
            self.reading.push(Reading {
                chunk,
                key,
                etag,
                block,
                last: true,
            });
        }
    }

    /// Take what the tier reports: a read that ended holds its block, or
    /// the tier said it does not.
    fn events(&mut self) {
        while let Some(event) = self.store.next_event() {
            match event {
                StoreEvent::DiskReady => {
                    if self.kills > 0 && self.store.disk_blocks() > 0 {
                        self.cases |= 1 << 2;
                    }
                }
                StoreEvent::DiskOff { .. }
                | StoreEvent::DiskReadOnly { .. }
                | StoreEvent::Saved { .. } => {
                    self.broken[4] = true;
                }
                StoreEvent::Read { chunk, ok } => self.read_ended(chunk, ok),
            }
        }
    }

    fn read_ended(&mut self, chunk: Extent, ok: bool) {
        let mut k = 0;
        while k < self.reading.len() {
            let r = self.reading[k];
            if r.chunk != chunk {
                k += 1;
                continue;
            }
            let _: Reading = self.reading.remove(k);
            if ok {
                self.cases |= 1;
                if !self.holds(chunk, (r.key, r.etag, r.block)) {
                    self.broken[0] = true;
                }
            } else if r.last {
                self.broken[2] = true;
            }
            let _: bool = self.store.release(&mut self.x, chunk);
        }
    }

    /// Whether the store's books agree, the chunks the driver holds
    /// counted.
    fn audit(&mut self) {
        let held: Vec<Extent> = self.reading.iter().map(|r| r.chunk).collect();
        if self.store.audit(&self.x, &held).is_err() {
            self.broken[1] = true;
        }
    }

    fn settled(&self) -> bool {
        self.phase == Phase::Done && self.store.at_rest() && self.reading.is_empty()
    }
}

/// The scenario: how often the process may be killed, whether the
/// backend may hold an operation back, which cases must be reached, and
/// how far to look.
#[derive(Clone, Copy)]
pub struct Tiers {
    bounds: Bounds,
    kills: u8,
    faults: Faults,
    cases: &'static [&'static str],
}

impl Tiers {
    /// The process may be killed up to `kills` times.
    pub fn new(bounds: Bounds, kills: u8) -> Tiers {
        Tiers {
            bounds,
            kills,
            faults: Faults::NONE,
            cases: &[],
        }
    }

    /// The backend may hold an operation back for a tick, each time a
    /// fault. A tick otherwise completes everything in flight, so that
    /// two operations started together always end together: held back,
    /// one of them is still in flight when the process is killed.
    pub fn held(mut self) -> Tiers {
        self.faults = Faults::NONE.with_delay(100_000);
        self
    }

    /// Require every case.
    pub fn all_cases(mut self) -> Tiers {
        self.cases = &CASES;
        self
    }
}

impl Scenario for Tiers {
    type Run = World;

    fn build(&self, chooser: Chooser) -> World {
        World::new(chooser, self.faults)
    }

    fn chooser<'r>(&self, run: &'r World) -> &'r Chooser {
        run.io.chooser()
    }

    fn step(&self, run: &mut World) -> Stepped {
        run.cases = 0;
        // The process may end here: a fault, as a power loss is, and
        // asked of the chooser as one.
        let may = run.kills < self.kills && !run.settled();
        if may && run.io.chooser_mut().chance(Fault::PowerLoss, 100_000) {
            run.kill();
            return Stepped::Going;
        }
        run.store.poll(&mut run.io, &mut run.x);
        run.events();
        // What comes next, the driver's next act or the backend's next
        // completion, is the chooser's to say whenever both can: every
        // way the run's acts fall between the completions is tried. A
        // store that keeps a log learns nothing until it has taken the
        // old one back, and the check at the end waits for each block.
        let acting =
            matches!(run.phase, Phase::Acts(_)) && run.store.disk_state() != DiskState::Opening;
        let ticking = !run.store.at_rest();
        let act = match (acting, ticking) {
            (true, true) => run.io.chooser_mut().below(Kind::Act, 2) == 0,
            (acts, _) => acts,
        };
        if act || matches!(run.phase, Phase::Check(..)) {
            run.act();
            run.store.poll(&mut run.io, &mut run.x);
            run.events();
        }
        if !act && !run.store.at_rest() {
            if run.io.tick(true, &mut run.out).is_err() {
                run.broken[4] = true;
                return Stepped::Ended;
            }
            while let Some(c) = run.out.pop() {
                if !run.store.on_completion(&mut run.io, &mut run.x, c) {
                    run.broken[3] = true;
                }
            }
            run.store.poll(&mut run.io, &mut run.x);
            run.events();
        }
        run.audit();
        if run.settled() {
            Stepped::Ended
        } else {
            Stepped::Going
        }
    }

    fn digest(&self, run: &World, d: &mut Digester) {
        let dead: Vec<BufId> = run.store.dead_buffers().collect();
        run.io.digest_except(&dead, d);
        run.store.digest(d);
        for (buf, from, to) in run.store.live_spans() {
            d.add(&(buf, from, to));
            d.add(&run.io.peek(buf)[from as usize..to as usize]);
        }
        d.add(&run.x);
        d.add(&run.truth);
        d.add(&run.reading);
        d.add(&run.phase);
        d.add(&run.after);
        d.add(&run.kills);
        d.add(&run.broken);
    }

    fn seen(&self, run: &World) -> Seen {
        let mut seen = Seen::new().settled(run.settled());
        for (i, broken) in run.broken.iter().enumerate() {
            if *broken {
                seen = seen.broken(i);
            }
        }
        for (local, name) in self.cases.iter().enumerate() {
            let case = CASES.iter().position(|c| c == name).expect("a case");
            if run.cases & (1 << case) != 0 {
                seen = seen.reached(local);
            }
        }
        seen
    }

    fn invariants(&self) -> &'static [&'static str] {
        &INVARIANTS
    }

    fn cases(&self) -> &'static [&'static str] {
        self.cases
    }

    fn bounds(&self) -> Bounds {
        self.bounds
    }
}
