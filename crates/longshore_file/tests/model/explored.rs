// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The file model explored: every decision of a short run (which
//! operation, on which file or name, the order of completions, the
//! backend's room, and where a fault or a power loss falls) answered in
//! every way the bounds allow, with the model's own checks, F1 to F10 and
//! C12, judged after every step and at the end. A run in which the disk made
//! an unsynced write or change to a directory durable for want of room
//! fails too: no power loss could undo it any more, so the runs in which it
//! was lost were never explored.
//!
//! The model checks by asserting. A step that fails one is caught, and the
//! run counts as having broken the contract; its message is kept, and the
//! list of answers that led to it replays as an ordinary run.

use super::campaigns::one;
use super::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use super::run::{Draws, Explore, Run};
use super::state::HState;
use super::world::Campaign;
use longshore_common::digest::Digest;
use longshore_common::digest::Digester;
use longshore_sim::choose::Chooser;
use std::cell::{Cell, RefCell};
use std::panic::{self, AssertUnwindSafe};
use std::sync::Once;

pub const CONTRACT: &str = "the file contract (F1 to F10, C12) holds at every step and at the end";
pub const ROOM: &str =
    "no unsynced write or change to a directory was made durable for want of room";
const INVARIANTS: [&str; 2] = [CONTRACT, ROOM];

/// The unsynced writes the explored disk keeps unless a test says otherwise.
const LOG: u32 = 64;

pub const POWER: &str = "power was lost";
pub const WAITED: &str = "work waited for room";
pub const POISONED: &str = "a file was poisoned";
pub const SEQUENCE: &str = "a sequence was under way";
const CASES: [&str; 4] = [POWER, WAITED, POISONED, SEQUENCE];

/// An exploration of the file model: `ops` operations of `campaign`, then
/// the end of the run, within `bounds`.
#[derive(Clone)]
pub struct Files {
    bounds: Bounds,
    campaign: Campaign,
    ops: usize,
    how: Explore,
    cases: &'static [&'static str],
    settle_each: bool,
    power_at_end: bool,
    trace: bool,
    log: u32,
}

/// The operations, by their index in the model's dispatch (`one`).
pub const OPEN: usize = 8;
pub const WRITE: usize = 0;
pub const READ: usize = 2;
pub const SYNC: usize = 3;
pub const CLOSE: usize = 7;
pub const TURNS: usize = 14;
pub const SEQUENCE_OP: usize = 6;
pub const SQUEEZE: usize = 17;
pub const DIR_SYNC: usize = 13;

/// What durability rests on: files and directories opened, written, read,
/// synced and closed.
pub const DURABILITY: [usize; 6] = [OPEN, WRITE, READ, SYNC, DIR_SYNC, CLOSE];

/// Operations in flight together: files opened, written, read, synced and
/// closed, sequences, the backend turned and its room squeezed.
pub const IN_FLIGHT: [usize; 8] = [OPEN, WRITE, READ, SYNC, CLOSE, SEQUENCE_OP, TURNS, SQUEEZE];

/// What durability rests on, with operations in flight together: files and
/// directories opened, written and synced, and the backend turned.
pub const DURABLE_IN_FLIGHT: [usize; 5] = [OPEN, WRITE, SYNC, DIR_SYNC, TURNS];

impl Files {
    pub fn new(campaign: Campaign, ops: usize, bounds: Bounds) -> Files {
        quiet_steps();
        Files {
            bounds: bounds.depth(ops as u32 + 2),
            campaign,
            ops,
            how: Explore {
                wide: false,
                palette: &[],
            },
            cases: &[],
            settle_each: false,
            power_at_end: false,
            trace: false,
            log: LOG,
        }
    }

    /// A disk that keeps `log` unsynced writes, 64 unless set: with too
    /// few, a run makes some durable for want of room, and breaks
    /// [`ROOM`].
    pub fn log(mut self, log: u32) -> Files {
        self.log = log;
        self
    }

    /// Print every step of a run, to replay one.
    pub fn traced(mut self) -> Files {
        self.trace = true;
        self
    }

    /// Each operation run to its end before the next: sequences of
    /// operations, deeper, rather than operations in flight together.
    pub fn settle_each(mut self) -> Files {
        self.settle_each = true;
        self
    }

    /// Every run ends with the power lost, outside the fault budget, so that
    /// whatever was promised durable is checked (F8).
    pub fn power_at_end(mut self) -> Files {
        self.power_at_end = true;
        self
    }

    /// Sizes and options explored too.
    pub fn wide(mut self) -> Files {
        self.how.wide = true;
        self
    }

    /// Only these operations, by their index in the dispatch.
    pub fn palette(mut self, palette: &'static [usize]) -> Files {
        self.how.palette = palette;
        self
    }

    /// Require these cases to be reached.
    pub fn cases(mut self, cases: &'static [&'static str]) -> Files {
        self.cases = cases;
        self
    }
}

/// One run, and how it went.
pub struct World {
    run: Run,
    broken: bool,
    ended: bool,
}

std::thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
    static LAST: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Panics during a step are the model's checks failing: kept, not printed.
/// Panics anywhere else print as they always have. Set when a scenario is
/// made, before any exploration builds its world in the arena: the
/// explorer then wraps this hook to run with the arena off, so the message
/// kept lies outside the world.
fn quiet_steps() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let printing = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if QUIET.with(Cell::get) {
                LAST.with(|l| *l.borrow_mut() = Some(info.to_string()));
            } else {
                printing(info);
            }
        }));
    });
}

/// What the last step that failed a check said, on this thread.
pub fn last_failure() -> Option<String> {
    LAST.with(|l| l.borrow_mut().take())
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Files {}

impl Scenario for Files {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        let mut run = Run::explored(self.campaign, chooser, self.how, self.log);
        run.trace = self.trace;
        World {
            run,
            broken: false,
            ended: false,
        }
    }

    fn chooser<'r>(&self, w: &'r World) -> &'r Chooser {
        w.run.rig.spy().inner().chooser()
    }

    fn chooser_mut<'r>(&self, w: &'r mut World) -> &'r mut Chooser {
        w.run.rig.io().inner_mut().chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &World, _: &World) -> Option<bool> {
        None
    }

    fn step(&self, w: &mut World) -> Stepped {
        let (ops, settle, power) = (self.ops, self.settle_each, self.power_at_end);
        let r = &mut w.run;
        QUIET.with(|q| q.set(true));
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
            if r.step == ops {
                if power {
                    r.settle();
                    r.power_loss();
                }
                r.finish();
                return true;
            }
            one(r);
            if settle {
                r.settle();
            }
            r.check();
            r.step += 1;
            false
        }));
        QUIET.with(|q| q.set(false));
        match outcome {
            Ok(false) => Stepped::Going,
            Ok(true) => {
                w.ended = true;
                Stepped::Ended
            }
            Err(_) => {
                w.broken = true;
                Stepped::Ended
            }
        }
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, w: &World, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        let r = &w.run;
        r.rig.digest(r.mark, d);
        r.st.digest(d);
        if let Draws::Explored { written, .. } = r.draws {
            d.add(&written);
        }
        d.add(&r.step);
        d.add(&r.lost);
        d.add(&r.poison_due);
        d.add(&r.squeeze);
        d.add(&r.pages_busy);
        d.add(&w.broken);
        d.add(&w.ended);
        into.add(&d.digest());
    }

    fn seen(&self, w: &World) -> Seen {
        let r = &w.run;
        let mut seen = Seen::new().settled(w.ended);
        if w.broken {
            seen = seen.broken(0);
        }
        let io = r.rig.spy().inner();
        if io.forced_writes() + io.forced_dir_changes() > 0 {
            seen = seen.broken(1);
        }
        let reached = [
            r.st.epoch > 1,
            r.rig.usage().waiting() > 0,
            r.st.handles
                .iter()
                .any(|h| matches!(h.state, HState::Poisoned(_))),
            !r.st.seqs.is_empty(),
        ];
        for (i, name) in CASES.iter().enumerate() {
            if reached[i] && self.cases.contains(name) {
                seen = seen.reached(self.cases.iter().position(|c| c == name).unwrap_or(0));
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

#[cfg(test)]
#[path = "explored/tests.rs"]
mod tests;
