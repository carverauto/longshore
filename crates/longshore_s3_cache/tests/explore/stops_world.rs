// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One run of the store across planned stops: the stage, and the driver
//! that plays the cache and the machine it runs on.

use crate::stage::{Checked, Got, Stage};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::digest::Digester;
use longshore_common::sim::Faults;
use longshore_s3_cache::store::{DiskFiles, StoreEvent, StoreSizes, Version, BLOCK_MIN};

const DRIVE: &str = "/drive.cache";
const LOG: &str = "/tier.log";

/// One thing the driver does.
#[derive(Clone, Copy)]
enum Act {
    /// The origin says the object is so many blocks at this ETag.
    Learn(usize, u8, u32),
    /// Fetch a block, if it is not cached.
    Fill(usize, u32),
    /// Ask for a block: from memory, or from disk.
    Look(usize, u32),
    /// Stop as planned: when the stop has ended the program exits, and
    /// is started again.
    Stop,
}

/// A run that fills the memory tier, stops, and after the start that
/// follows fetches another object, so that chunks the stop wrote are
/// written again.
const RUN: [Act; 9] = [
    Act::Learn(0, 1, 2),
    Act::Fill(0, 0),
    Act::Fill(0, 1),
    Act::Stop,
    Act::Learn(1, 1, 2),
    Act::Fill(1, 0),
    Act::Fill(1, 1),
    Act::Look(0, 0),
    Act::Look(1, 0),
];

/// Two chunks in memory, two on one drive, two objects, a log, and room
/// kept for a save.
fn sizes() -> StoreSizes {
    StoreSizes::new(2, 2)
        .with_block(BLOCK_MIN)
        .with_key_max(8)
        .with_disk(2, 1)
        .with_disk_ops(2, 2)
        .with_log()
        .with_log_most(0)
        .with_save()
        .with_token_base(1 << 40)
}

/// What the driver is doing.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// The acts of the run, from this one.
    Acts(usize),
    /// The stop that act began is under way.
    Stopping(usize),
    /// After a start, and at the end: every block of every object the
    /// store knows asked for, from this key and block, each when nothing
    /// else is in flight.
    Check(usize, u32),
    Done,
}

/// What the driver knows of the mark of a planned stop.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    /// No stop has ended, or a start since has been looked at.
    None,
    /// A stop ended with its mark.
    Written,
    /// A start after it came to be ready: it took the log back, or
    /// started cold.
    Taken,
    /// And then power was lost: the start that follows is cold.
    Crashed,
}

/// One run: the stage, and the driver's books.
pub struct World {
    pub stage: Stage,
    pub phase: Phase,
    /// What the driver goes on with when a check is done.
    pub after: Phase,
    /// Times the process ended unplanned.
    pub ends: u8,
    /// The boot of the machine, and the start of the program, by number.
    pub boot: u8,
    pub start: u8,
    /// A stop ended in this step: set by its event, taken by the restart
    /// at the step's end.
    pub ended: bool,
    /// What a stop that ended left on disk, for the check of the start
    /// after it to find, and whether that start is in another boot.
    pub promised: Option<(u32, bool)>,
    /// Blocks the store named when it came to be ready, or when the
    /// check at the end began; and blocks the check under way has found.
    pub named: Option<u32>,
    pub found: u32,
    pub mark: Mark,
    pub broken: [bool; 6],
    pub cases: u8,
}

impl World {
    pub fn new(chooser: Chooser) -> World {
        let mut world = World {
            stage: Stage::new(chooser, Faults::NONE, sizes(), (5, 2)),
            phase: Phase::Acts(0),
            after: Phase::Done,
            ends: 0,
            boot: 0,
            start: 0,
            ended: false,
            promised: None,
            named: None,
            found: 0,
            mark: Mark::None,
            broken: [false; 6],
            cases: 0,
        };
        world.open();
        world
    }

    /// Open the cache files and the log, as this start of the program in
    /// this boot of the machine.
    fn open(&mut self) {
        let (boot, run) = ([0xb0 + self.boot; 16], [self.start + 1; 16]);
        let files = DiskFiles::new(&[DRIVE]).with_log(LOG, boot, run);
        let s = &mut self.stage;
        if s.store.open_disk(&mut s.io, &mut s.x, &files).is_err() {
            self.broken[5] = true;
        }
    }

    /// The program is started again on the same files, after the machine
    /// lost power or with the machine as it was: first it asks for all
    /// its log gave it, and then goes on with `after`.
    fn again(&mut self, power: bool, after: Phase) {
        if power {
            self.stage.io.power_loss();
            self.boot += 1;
        } else {
            self.stage.io.process_exit();
        }
        self.start += 1;
        self.stage.fresh();
        (self.phase, self.after) = (Phase::Check(0, 0), after);
        (self.named, self.found, self.ended) = (None, 0, false);
        self.open();
    }

    /// The process is killed, or the machine loses power.
    pub fn crash(&mut self, power: bool) {
        let after = match self.phase {
            // A stop that did not end is begun again.
            Phase::Stopping(act) => {
                self.cases |= 1 << 3;
                Phase::Acts(act)
            }
            Phase::Check(..) => self.after,
            Phase::Acts(_) | Phase::Done => self.phase,
        };
        // Whatever a stop promised, it promised the start that follows
        // it undisturbed.
        self.promised = None;
        if power && self.mark == Mark::Taken {
            self.mark = Mark::Crashed;
        }
        self.ends += 1;
        self.again(power, after);
    }

    /// Whether a planned stop ended in this step.
    pub const fn stopped(&self) -> bool {
        self.ended
    }

    /// The program exits after its stop, and is started again: in the
    /// same boot, or after the machine was rebooted.
    pub fn restart(&mut self, power: bool) {
        let Phase::Stopping(act) = self.phase else {
            self.broken[5] = true;
            return;
        };
        self.promised = Some((self.stage.store.disk_blocks() as u32, power));
        self.mark = Mark::Written;
        let after = if act + 1 < RUN.len() {
            Phase::Acts(act + 1)
        } else {
            Phase::Done
        };
        self.again(power, after);
    }

    /// What a request or a read that ended gave: bytes that are the
    /// block's, or the tier said it has none.
    fn judge(&mut self, got: Got) {
        self.broken[0] |= got.wrong;
        self.broken[2] |= got.lost;
        self.found += got.good_last;
    }

    /// The next thing the driver does.
    pub fn act(&mut self) {
        let next = match self.phase {
            Phase::Acts(next) => next,
            Phase::Check(key, block) => return self.check(key, block),
            Phase::Stopping(_) | Phase::Done => return,
        };
        match RUN[next] {
            Act::Learn(key, etag, blocks) => {
                self.stage.truth[key] = (etag, blocks);
                let _: Option<Version> = self.stage.version(key);
            }
            Act::Fill(key, block) => self.stage.fill(key, block),
            Act::Look(key, block) => {
                let got = self.stage.look(key, block);
                self.judge(got);
            }
            Act::Stop => {
                let s = &mut self.stage;
                if s.store.save(&mut s.io, &mut s.x).is_err() {
                    self.broken[5] = true;
                }
                self.phase = Phase::Stopping(next);
                return;
            }
        }
        if next + 1 < RUN.len() {
            self.phase = Phase::Acts(next + 1);
        } else {
            (self.phase, self.after) = (Phase::Check(0, 0), Phase::Done);
        }
    }

    /// One step of the check a start begins with, and the run ends with.
    fn check(&mut self, key: usize, block: u32) {
        match self.stage.check(key, block) {
            Checked::Wait => {}
            Checked::Next(key, block, got) => {
                self.begun();
                self.phase = Phase::Check(key, block);
                self.judge(got);
            }
            Checked::Done => {
                self.begun();
                self.checked();
            }
        }
    }

    /// A check has come to ask its first block: the start's own reads
    /// have ended.
    fn begun(&mut self) {
        if self.phase != Phase::Check(0, 0) {
            return;
        }
        if self.promised.is_some() && self.stage.store.memory_blocks() > 0 {
            self.cases |= 1 << 2;
        }
        if self.named.is_none() {
            self.named = Some(self.cached());
        }
    }

    /// A check has asked for every block: what the store named and what
    /// a stop promised the start was found, and the driver goes on.
    fn checked(&mut self) {
        // A block the store named and then found amiss, and dropped on
        // its own, is as much missing as one a request found amiss.
        if self.named.take() != Some(self.found) {
            self.broken[2] = true;
        }
        if let Some((blocks, rebooted)) = self.promised.take() {
            if self.found != blocks {
                self.broken[3] = true;
            } else if rebooted && blocks > 0 {
                self.cases |= 1 << 1;
            }
        }
        (self.phase, self.found) = (self.after, 0);
    }

    /// Let the store start what waits, and take what the tier reports.
    pub fn poll(&mut self) {
        let s = &mut self.stage;
        s.store.poll(&mut s.io, &mut s.x);
        while let Some(event) = self.stage.store.next_event() {
            match event {
                StoreEvent::DiskReady => self.ready(),
                StoreEvent::Saved { .. } if matches!(self.phase, Phase::Stopping(_)) => {
                    self.ended = true;
                    self.cases |= 1;
                }
                StoreEvent::DiskOff { .. }
                | StoreEvent::DiskReadOnly { .. }
                | StoreEvent::Saved { .. } => {
                    self.broken[5] = true;
                }
                StoreEvent::Read { chunk, ok } => {
                    let got = self.stage.ended(chunk, ok);
                    self.judge(got);
                }
            }
        }
    }

    /// Blocks the store has, in memory and on disk.
    fn cached(&self) -> u32 {
        (self.stage.store.memory_blocks() + self.stage.store.disk_blocks()) as u32
    }

    /// A start has taken its log back, or started cold.
    fn ready(&mut self) {
        self.named = Some(self.cached());
        match self.mark {
            Mark::Written => self.mark = Mark::Taken,
            Mark::Crashed => {
                if self.stage.store.paths() == 0 {
                    self.cases |= 1 << 4;
                }
                self.mark = Mark::None;
            }
            Mark::None | Mark::Taken => {}
        }
    }

    pub fn settled(&self) -> bool {
        self.phase == Phase::Done && self.stage.store.at_rest() && self.stage.quiet()
    }

    /// All that can change what the run does next. A stop that ended in
    /// a step is taken in that step.
    pub fn digest(&self, d: &mut Digester) {
        self.stage.digest(d);
        d.add(&(self.phase, self.after));
        d.add(&(self.ends, self.boot, self.start));
        d.add(&(self.promised, self.named, self.found, self.mark));
        d.add(&self.broken);
    }
}
