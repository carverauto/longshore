// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The store explored across planned stops: a run that fills its memory
//! tier, stops as planned, and starts again on the same files, in the
//! same boot or after a reboot; then writes its chunks again. At any
//! point the process may be killed or the machine lose power, and what
//! of each write that was not synced outlasts a power loss is asked of
//! the chooser: all of it, none, or a part.
//!
//! What a start names must be there, whatever came before it: a stop
//! that ended or did not, a mark that stands or was written over, chunks
//! written since. And what a stop that ended saved, the start after it
//! has.

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::stops_world::{Phase, World};
use longshore_common::digest::Digester;
use longshore_s3_cache::store::DiskState;
use longshore_sim::choose::{Chooser, Fault, Kind, LongshoreFaults};

pub const BYTES: &str =
    "a block found in memory or read from disk holds the bytes of the object it was asked for";
pub const BOOKS: &str = "the store's books agree at every quiet point";
pub const TRUE: &str =
    "after a start and at the end, with nothing else in flight, every block the store names is there";
pub const SAVED: &str =
    "the start after a planned stop that ended has every block the stop left on disk";
pub const OWNED: &str = "every completion is the store's";
pub const MOVING: &str = "the tier is never off, and the simulator never stuck, before the end";
const INVARIANTS: [&str; 6] = [BYTES, BOOKS, TRUE, SAVED, OWNED, MOVING];

pub const CASES: [&str; 5] = [
    "a planned stop that ends with its mark",
    "a start in another boot that has what the stop saved",
    "a saved block brought back to memory by the start",
    "the process ended while a stop was under way",
    "a start after a crash that finds the mark written over and starts cold",
];

/// How a process ends, where the scenario leaves a choice.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The process is killed; the machine goes on.
    Kill,
    /// The machine loses power.
    Power,
    /// Either, as the chooser says.
    Either,
}

/// The scenario: how often the process may end unplanned and how, how
/// the machine goes on after a planned stop, which cases must be
/// reached, and how far to look.
#[derive(Clone, Copy)]
pub struct Stops {
    bounds: Bounds,
    ends: u8,
    crash: End,
    restart: End,
    cases: &'static [&'static str],
}

impl Stops {
    /// The process may end unplanned up to `ends` times, as `crash`
    /// says; after a planned stop the machine goes on as `restart` says.
    pub fn new(bounds: Bounds, ends: u8, (crash, restart): (End, End)) -> Stops {
        Stops {
            bounds,
            ends,
            crash,
            restart,
            cases: &[],
        }
    }

    /// Require these cases.
    pub fn cases(mut self, cases: &'static [&'static str]) -> Stops {
        self.cases = cases;
        self
    }

    /// Whether the machine loses power, where `end` leaves it open.
    fn power(end: End, run: &mut World) -> bool {
        match end {
            End::Kill => false,
            End::Power => true,
            End::Either => run.stage.io.chooser_mut().below(Kind::Act, 2) == 1,
        }
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Stops {}

impl Scenario for Stops {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        World::new(chooser)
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
        // The process may end here: a fault, and asked of the chooser as
        // one.
        let may = run.ends < self.ends && !run.settled();
        if may
            && run
                .stage
                .io
                .chooser_mut()
                .chance(Fault::POWER_LOSS, 100_000)
        {
            let power = Stops::power(self.crash, run);
            run.crash(power);
            return Stepped::Going;
        }
        run.poll();
        // What comes next, the driver's next act or the backend's next
        // completion, is the chooser's to say whenever both can.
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
                Ok(owned) => run.broken[4] |= !owned,
                Err(()) => {
                    run.broken[5] = true;
                    return Stepped::Ended;
                }
            }
            run.poll();
        }
        run.broken[1] |= !run.stage.audit();
        // A stop that has ended: the program exits, and is started
        // again.
        if run.stopped() {
            let power = Stops::power(self.restart, run);
            run.restart(power);
        }
        if run.settled() {
            Stepped::Ended
        } else {
            Stepped::Going
        }
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, run: &World, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        run.digest(d);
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
