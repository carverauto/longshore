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

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::stage::{Checked, Got, Stage};
use longshore_common::digest::Digester;
use longshore_s3_cache::store::{
    DiskFiles, DiskState, Path, StoreEvent, StoreSizes, Version, BLOCK_MIN,
};
use longshore_sim::choose::{Chooser, Fault, Kind, LongshoreFaults};
use longshore_sim::Faults;

pub const BYTES: &str =
    "a block found in memory or read from disk holds the bytes of the object it was asked for";
pub const BOOKS: &str = "the store's books agree at every quiet point";
pub const TRUE: &str =
    "after a start and at the end, with nothing else in flight, every block the store names is there";
pub const OWNED: &str = "every completion is the store's";
pub const MOVING: &str = "the tier is never off, and the simulator never stuck, before the end";
const INVARIANTS: [&str; 5] = [BYTES, BOOKS, TRUE, OWNED, MOVING];

const CASES: [&str; 7] = [
    "a block read back from disk",
    "the process killed with a read, a write or an append in flight",
    "a start that takes blocks back from the log",
    "an object that changes with work in flight",
    "the log rewritten while the store runs",
    "the process killed while the log is rewritten",
    "a start that takes blocks back from a log that was rewritten",
];

const DRIVE: &str = "drive.cache";
const LOG: &str = "tier.log";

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

/// Two chunks in memory, two on one drive, two objects, and a log that
/// is rewritten past `most` bytes: never, for 0.
fn sizes(most: u64) -> StoreSizes {
    StoreSizes::new(2, 2)
        .with_block(BLOCK_MIN)
        .with_key_max(8)
        .with_disk(2, 1)
        .with_disk_ops(2, 2)
        .with_log()
        .with_log_most(most)
        .with_token_base(1 << 40)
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

/// One run: the stage, and the driver's books.
pub struct World {
    stage: Stage,
    phase: Phase,
    /// What the driver goes on with when a check is done.
    after: Phase,
    kills: u8,
    /// The length of the log when it was last looked at, and whether it
    /// has been rewritten in this run of the scenario.
    log_was: u64,
    rewrote: bool,
    broken: [bool; 5],
    cases: u8,
}

impl World {
    fn new(chooser: Chooser, faults: Faults, most: u64) -> World {
        let mut world = World {
            stage: Stage::new(chooser, faults, sizes(most), (5, 2)),
            phase: Phase::Acts(0),
            after: Phase::Done,
            kills: 0,
            log_was: 0,
            rewrote: false,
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
        let s = &mut self.stage;
        if s.store.open_disk(&mut s.io, &mut s.x, &files).is_err() {
            self.broken[4] = true;
        }
    }

    /// The process is killed, and started again on the same files.
    fn kill(&mut self) {
        if !self.stage.store.at_rest() && self.stage.store.disk_state() == DiskState::Ready {
            self.cases |= 1 << 1;
        }
        if self.stage.store.log_rewriting() {
            self.cases |= 1 << 5;
        }
        self.stage.io.process_exit();
        (self.kills, self.log_was) = (self.kills + 1, 0);
        self.stage.fresh();
        // The start that follows first asks for all its log gave it, and
        // then goes on where the driver was.
        if !matches!(self.phase, Phase::Check(..)) {
            self.after = self.phase;
        }
        self.phase = Phase::Check(0, 0);
        self.open();
    }

    /// What a request or a read that ended gave: bytes that are the
    /// block's, or the tier said it has none.
    fn judge(&mut self, got: Got, read: bool) {
        self.broken[0] |= got.wrong;
        self.broken[2] |= got.lost;
        if read && got.good > 0 {
            self.cases |= 1;
        }
    }

    /// The next thing the driver does.
    fn act(&mut self) {
        let next = match self.phase {
            Phase::Acts(next) => next,
            Phase::Check(key, block) => {
                match self.stage.check(key, block) {
                    Checked::Wait => {}
                    Checked::Done => self.phase = self.after,
                    Checked::Next(key, block, got) => {
                        self.phase = Phase::Check(key, block);
                        self.judge(got, false);
                    }
                }
                return;
            }
            Phase::Done => return,
        };
        match RUN[next] {
            Act::Learn(key, etag, blocks) => {
                if self.stage.truth[key].0 != 0 && !self.stage.store.at_rest() {
                    self.cases |= 1 << 3;
                }
                self.stage.truth[key] = (etag, blocks);
                let _: Option<Version> = self.stage.version(key);
            }
            Act::Fill(key, block) => self.stage.fill(key, block),
            Act::Look(key, block) => {
                let got = self.stage.look(key, block);
                self.judge(got, false);
            }
            Act::Forget(key) => {
                self.stage.truth[key] = (0, 0);
                let s = &mut self.stage;
                let _: bool = s
                    .store
                    .forget(&mut s.x, Path::new(0, crate::stage::KEYS[key]));
            }
        }
        if next + 1 < RUN.len() {
            self.phase = Phase::Acts(next + 1);
        } else {
            (self.phase, self.after) = (Phase::Check(0, 0), Phase::Done);
        }
    }

    /// Let the store start what waits, and take what the tier reports.
    fn poll(&mut self) {
        let s = &mut self.stage;
        s.store.poll(&mut s.io, &mut s.x);
        // A log that is shorter than it was has been rewritten.
        let log = self.stage.store.log_bytes();
        if log < self.log_was {
            (self.cases, self.rewrote) = (self.cases | 1 << 4, true);
        }
        self.log_was = log;
        while let Some(event) = self.stage.store.next_event() {
            match event {
                StoreEvent::DiskReady => {
                    if self.kills > 0 && self.stage.store.disk_blocks() > 0 {
                        self.cases |= 1 << 2;
                        if self.rewrote {
                            self.cases |= 1 << 6;
                        }
                    }
                }
                StoreEvent::DiskOff { .. }
                | StoreEvent::DiskReadOnly { .. }
                | StoreEvent::Saved { .. } => {
                    self.broken[4] = true;
                }
                StoreEvent::Read { chunk, ok } => {
                    let got = self.stage.ended(chunk, ok);
                    self.judge(got, true);
                }
            }
        }
    }

    fn settled(&self) -> bool {
        self.phase == Phase::Done && self.stage.store.at_rest() && self.stage.quiet()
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
    /// The length past which the store's log is rewritten; 0 for never.
    most: u64,
    cases: &'static [&'static str],
}

impl Tiers {
    /// The process may be killed up to `kills` times.
    pub fn new(bounds: Bounds, kills: u8) -> Tiers {
        Tiers {
            bounds,
            kills,
            faults: Faults::NONE,
            most: 0,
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

    /// The store rewrites its log whenever it has doubled: several
    /// times in a run. Every case is required, those of a rewrite too.
    pub fn rewriting(mut self) -> Tiers {
        (self.most, self.cases) = (1, &CASES);
        self
    }

    /// Require every case of a log that is not rewritten.
    pub fn all_cases(mut self) -> Tiers {
        self.cases = &CASES[..4];
        self
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Tiers {}

impl Scenario for Tiers {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        World::new(chooser, self.faults, self.most)
    }

    fn chooser<'r>(&self, run: &'r World) -> &'r Chooser {
        run.stage.io.chooser()
    }

    fn chooser_mut<'r>(&self, run: &'r mut World) -> &'r mut Chooser {
        run.stage.io.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &World, _: &World) -> Option<bool> {
        None
    }

    fn step(&self, run: &mut World) -> Stepped {
        run.cases = 0;
        // The process may end here: a fault, as a power loss is, and
        // asked of the chooser as one.
        let may = run.kills < self.kills && !run.settled();
        if may
            && run
                .stage
                .io
                .chooser_mut()
                .chance(Fault::POWER_LOSS, 100_000)
        {
            run.kill();
            return Stepped::Going;
        }
        run.poll();
        // What comes next, the driver's next act or the backend's next
        // completion, is the chooser's to say whenever both can: every
        // way the run's acts fall between the completions is tried. A
        // store that keeps a log learns nothing until it has taken the
        // old one back, and the check at the end waits for each block.
        let opening = run.stage.store.disk_state() == DiskState::Opening;
        let acting = matches!(run.phase, Phase::Acts(_)) && !opening;
        let ticking = !run.stage.store.at_rest();
        let act = match (acting, ticking) {
            (true, true) => run.stage.io.chooser_mut().below(Kind::Act, 2) == 0,
            (acts, _) => acts,
        };
        if act || matches!(run.phase, Phase::Check(..)) {
            run.act();
            run.poll();
        }
        if !act && !run.stage.store.at_rest() {
            match run.stage.tick() {
                Ok(owned) => run.broken[3] |= !owned,
                Err(()) => {
                    run.broken[4] = true;
                    return Stepped::Ended;
                }
            }
            run.poll();
        }
        run.broken[1] |= !run.stage.audit();
        if run.settled() {
            Stepped::Ended
        } else {
            Stepped::Going
        }
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, run: &World, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        run.stage.digest(d);
        d.add(&run.phase);
        d.add(&run.after);
        d.add(&(run.kills, run.rewrote));
        d.add(&run.broken);
        into.add(&d.digest());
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
