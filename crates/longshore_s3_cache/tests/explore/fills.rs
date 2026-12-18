// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The fills explored: requests of a cache read the two blocks of an
//! object through the fills, which fetch them from the in-tree origin
//! through the S3 store on the same backend, one fetch at a time with
//! room for one more to wait and a slow one raced; while the origin
//! stalls a request and the object is stored anew underneath. Whether
//! the driver does its next thing or the backend completes what is in
//! flight is the chooser's to say at every step, and so is every order
//! of completions and every fault within the bounds.
//!
//! A block the fills enter is the bytes of the version it is entered
//! under; each request that stays is answered once, and none that left;
//! the books agree; and at the end nothing waits and no chunk is held.

use crate::covered;
use crate::explore::{
    self, explore, replay, Bounds, ExploreError, KeptInArena, Scenario, Seen, Stepped,
};
use crate::fills_world::World;
use longshore_common::digest::Digester;
use longshore_s3_cache::fill::FillSizes;
use longshore_sim::choose::{Chooser, Kind};
use longshore_sim::Faults;

pub const BYTES: &str = "a block the fills enter is the bytes of the version it is entered under";
pub const ONCE: &str = "each request that stays is answered exactly once, and none that left";
pub const BOOKS: &str = "the books of the fills and of the store agree after every step";
pub const OWNED: &str = "every completion and every ended operation is someone's";
pub const MOVING: &str = "the simulator is never stuck before the end";
pub const REST: &str = "at the end no chunk is held but by a block";
const INVARIANTS: [&str; 6] = [BYTES, ONCE, BOOKS, OWNED, MOVING, REST];

const CASES: [&str; 7] = [
    "a request that waits for another's fetch",
    "a fetch that waits its turn",
    "a slow fetch asked for a second time",
    "a fetch answered while its other request runs on",
    "an object found changed while its blocks were fetched",
    "a request that started over and got its block of the new version",
    "a request that left while it waited",
];
const CHANGING_CASES: [&str; 5] = [CASES[0], CASES[1], CASES[4], CASES[5], CASES[6]];
const RACING_CASES: [&str; 2] = [CASES[2], CASES[3]];

/// One thing the driver does.
#[derive(Clone, Copy)]
enum Act {
    /// A request for a block of the object.
    Read(u32),
    /// The origin stalls the next request it is sent.
    Stall,
    /// The object is stored anew underneath.
    Change,
    /// The request that has waited longest goes away.
    Leave,
}

/// Two requests that meet the path unknown and wait on one question,
/// then on the fetches of the two blocks, one at a time; a third that
/// joins one; the object changed underneath while its blocks are
/// fetched; one more request after; and one that goes away.
const CHANGING: [Act; 6] = [
    Act::Read(0),
    Act::Read(1),
    Act::Read(1),
    Act::Change,
    Act::Read(0),
    Act::Leave,
];

/// A request, the origin told to stall the next request it is sent, and
/// a second request for the same block.
const RACING: [Act; 3] = [Act::Read(0), Act::Stall, Act::Read(0)];

/// One fetch at a time, room for one more to wait, and one request to
/// the origin a fetch.
fn changing() -> FillSizes {
    FillSizes::new(1, 8)
        .with_room(1)
        .with_attempts(1)
        .with_key_max(8)
}

/// And one second request for a slow fetch.
fn racing() -> FillSizes {
    changing().with_races(1)
}

/// One run: the world, and how far the driver is.
pub struct Run {
    world: World,
    act: usize,
    ended: bool,
}

/// The scenario: which faults the backend may place, which cases must be
/// reached, and how far to look.
#[derive(Clone, Copy)]
pub struct Filling {
    bounds: Bounds,
    faults: Faults,
    acts: &'static [Act],
    sizes: FillSizes,
    cases: &'static [&'static str],
}

impl Filling {
    /// The object changed while its blocks are fetched.
    pub fn changing(bounds: Bounds) -> Filling {
        Filling {
            bounds,
            faults: Faults::NONE,
            acts: &CHANGING,
            sizes: changing(),
            cases: &[],
        }
    }

    /// A fetch stalled and raced.
    pub fn racing(bounds: Bounds) -> Filling {
        Filling {
            acts: &RACING,
            sizes: racing(),
            ..Filling::changing(bounds)
        }
    }

    /// The backend may reset a connection, each time a fault.
    pub fn resets(mut self) -> Filling {
        self.faults = Faults::NONE.with_reset(100_000);
        self
    }

    /// Require the cases of a change: a request waiting on another's
    /// fetch, a fetch waiting its turn, the object found changed, a
    /// request answered from the new version, one that left.
    pub fn changing_cases(mut self) -> Filling {
        self.cases = &CHANGING_CASES;
        self
    }

    /// Require the cases of a race: a fetch raced, and answered while
    /// its other request runs on.
    pub fn racing_cases(mut self) -> Filling {
        self.cases = &RACING_CASES;
        self
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Filling {}

impl Scenario for Filling {
    type World = Run;

    fn build(&self, chooser: Chooser) -> Run {
        Run {
            world: World::new(chooser, self.faults, self.sizes),
            act: 0,
            ended: false,
        }
    }

    fn chooser<'r>(&self, run: &'r Run) -> &'r Chooser {
        run.world.io.chooser()
    }

    fn chooser_mut<'r>(&self, run: &'r mut Run) -> &'r mut Chooser {
        run.world.io.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &Run, _: &Run) -> Option<bool> {
        None
    }

    fn step(&self, run: &mut Run) -> Stepped {
        let w = &mut run.world;
        w.cases = 0;
        w.collect();
        // The driver's next act or the backend's next completion, as the
        // chooser says whenever both can come: every way the acts fall
        // between the completions is tried.
        let (acting, ticking) = (run.act < self.acts.len(), !w.quiet());
        let act = match (acting, ticking) {
            (true, true) => w.io.chooser_mut().below(Kind::Act, 2) == 0,
            (acts, _) => acts,
        };
        if act {
            match self.acts[run.act] {
                Act::Read(block) => w.read(block),
                Act::Stall => w.stall(),
                Act::Change => w.change(),
                Act::Leave => w.leave(),
            }
            run.act += 1;
        } else if ticking && !w.tick() {
            run.ended = true;
            return Stepped::Ended;
        }
        w.collect();
        w.audit();
        if run.act == self.acts.len() && w.quiet() {
            w.end();
            run.ended = true;
            return Stepped::Ended;
        }
        Stepped::Going
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, run: &Run, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        run.world.digest(d);
        d.add(&(run.act, run.ended));
        into.add(&d.digest());
    }

    fn seen(&self, run: &Run) -> Seen {
        let mut seen = Seen::new().settled(run.ended);
        for (i, broken) in run.world.broken.iter().enumerate() {
            if *broken {
                seen = seen.broken(i);
            }
        }
        for (local, name) in self.cases.iter().enumerate() {
            let case = CASES.iter().position(|c| c == name).expect("a case");
            if run.world.cases & (1 << case) != 0 {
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

/// What the simulator chooses on its own (how long a zero-copy send
/// keeps its buffer, and whether it reports at once) takes its usual
/// course: every body here is sent so, and each send would multiply the
/// runs by what changes nothing the fills see.
fn bounds(faults: u32, orders: u32) -> Bounds {
    Bounds::new()
        .usual(Kind::Odds)
        .usual(Kind::Wait)
        .faults(faults)
        .orders(orders)
        .depth(600)
        .timeout(crate::limit(900))
        .states(200_000_000)
}

/// The object changed while its blocks are fetched, within `faults`
/// resets and `orders` departures from the first order of completions.
fn changes(faults: u32, orders: u32) -> Filling {
    let scenario = Filling::changing(bounds(faults, orders));
    if faults > 0 {
        scenario.resets()
    } else {
        scenario
    }
}

/// A fetch stalled and raced, every completion in its first order: the
/// stall is a second of the backend's time, at each step of which the
/// simulator picks where to look first though nothing completes, and a
/// departure there changes nothing but the budget. The driver's acts
/// still fall between any two completions.
fn races() -> Filling {
    Filling::racing(bounds(0, 0))
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn an_object_changed_under_its_fills_up_to_two_departures_reaches_its_cases() {
    let report = covered(&changes(0, 2).changing_cases());
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn an_object_changed_under_its_fills_with_a_reset_anywhere_keeps_the_invariants() {
    let report = covered(&changes(1, 0));
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn a_stalled_fill_raced_reaches_its_cases() {
    // Three acts, each between any two completions, in their first
    // order: a few dozen states, each of the race's.
    let report = covered(&races().racing_cases());
    assert!(report.states() > 40, "{report}");
}

#[test]
fn a_list_of_answers_that_breaks_nothing_of_the_fills_replays_clean() {
    assert!(replay(&changes(1, 1), &[]).broken().is_empty());
    assert!(replay(&races(), &[]).broken().is_empty());
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "cache_fill_without_if_match"),
    ignore = "needs --cfg longshore_mutant=\"cache_fill_without_if_match\""
)]
fn a_fill_without_if_match_is_found() {
    // No fault: the object changes between the fetches of its blocks.
    let scenario = changes(0, 1);
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, BYTES, "{failure}");
    assert!(replay(&scenario, answers).broken().contains(&BYTES));
}
