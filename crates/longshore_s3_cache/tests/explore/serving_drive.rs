// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the explorations of serving share: the properties, a run of one
//! and its driver, which does its acts between any two ticks as the
//! chooser says, and the judging of what each client received.

use crate::explore::{Scenario, Seen, Stepped};
use crate::peer::{At, End};
use crate::serving_world::{Act, World};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::digest::Digester;

/// One run of `scenario` that answers every decision 0, as the explorer's
/// first run does: the decisions each step asked, for bounding a
/// scenario before it is explored, and what it saw at the end.
pub fn measure<S: Scenario>(scenario: &S) -> (Vec<usize>, Seen) {
    let zeros = vec![0; 100_000];
    let mut run = scenario.build(Chooser::scripted(scenario.bounds().script(&zeros)));
    let mut asked = Vec::new();
    let used = |r: &S::Run| scenario.chooser(r).script().map_or(0, |s| s.used());
    for _ in 0..scenario.bounds().steps_max() {
        let before = used(&run);
        let stepped = scenario.step(&mut run);
        asked.push(used(&run) - before);
        if stepped == Stepped::Ended {
            break;
        }
    }
    (asked, scenario.seen(&run))
}

pub const BYTES: &str =
    "no buffer is written while a zero-copy send reads it: a send carries its block's bytes, never another's";
pub const ONCE: &str =
    "every request ends exactly once, with one of its answers whole, or a part of one if its client hung up";
pub const BOOKS: &str = "the cache's books agree after every completion and every poll";
pub const OWNED: &str = "every completion has an owner";
pub const MOVING: &str = "the simulator is never stuck before the end";
pub const REST: &str =
    "at the end no connection is open, nothing waits or is in flight, and no chunk is held but by a block";
pub const INVARIANTS: [&str; 6] = [BYTES, ONCE, BOOKS, OWNED, MOVING, REST];

/// A run: the world, how far the driver is, and what it found.
pub struct Run {
    pub world: World,
    /// The acts done, a bit each.
    pub done: u16,
    pub ended: bool,
    /// A client received what none of its answers is.
    pub wrong: bool,
    /// Something was left at the end.
    pub left: bool,
    /// The cases the last step reached, a bit each in the scenario's own
    /// list of every case.
    pub cases: u16,
}

impl Run {
    pub fn new(world: World) -> Run {
        Run {
            world,
            done: 0,
            ended: false,
            wrong: false,
            left: false,
            cases: 0,
        }
    }

    /// One step: the driver's next act or a tick, as the chooser says;
    /// `start` gives client `i` its request. A hang-up comes only after
    /// its client started, and is done by itself once the client is.
    /// The act, if it was one.
    pub fn step(&mut self, acts: &[Act], start: impl Fn(&mut World, usize)) -> Option<Act> {
        self.cases = 0;
        for (k, act) in acts.iter().enumerate() {
            if let Act::HangUp(i) = *act {
                if matches!(self.world.peers[i].at, At::Closing | At::Done) {
                    self.done |= 1 << k;
                }
            }
        }
        let open: Vec<usize> = (0..acts.len())
            .filter(|k| self.done & (1 << k) == 0)
            .filter(|k| match acts[*k] {
                Act::Start(_) => true,
                Act::HangUp(i) => self.world.peers[i].at != At::Idle,
            })
            .collect();
        let Some(chosen) = self.world.choose(open.len()) else {
            if !self.world.tick() {
                self.ended = true;
            }
            return None;
        };
        let k = open[chosen];
        self.done |= 1 << k;
        match acts[k] {
            Act::Start(i) => start(&mut self.world, i),
            Act::HangUp(i) => self.world.hang_up(i),
        }
        Some(acts[k])
    }

    /// Whether every act is done and the world has settled.
    pub fn over(&self, acts: &[Act]) -> bool {
        self.done.count_ones() as usize == acts.len()
            && self
                .world
                .peers
                .iter()
                .all(|p| p.at == At::Idle || p.done())
            && self.world.settled()
    }

    /// Whether client `i` has received what one of `answers` starts with,
    /// and, if the cache ended its connection, one of them whole, unless
    /// `broke` says a fault broke it. A client that has all it waited for,
    /// or hung up, has the start of one.
    pub fn judge(&mut self, i: usize, answers: &[&[u8]], broke: bool) {
        let got = self.world.received(i);
        let begun = answers.iter().any(|a| a.starts_with(got));
        let whole = answers.contains(&got);
        let fine = match self.world.peers[i].end {
            None | Some(End::Failed(0) | End::Whole) => begun,
            Some(End::Finished) => whole || (broke && begun),
            Some(End::Failed(_)) => broke && begun,
        };
        self.wrong |= !fine;
    }

    pub fn digest(&self, d: &mut Digester) {
        self.world.digest(d);
        d.add(&(self.done, self.ended, self.wrong, self.left));
    }

    /// The properties that hold, [`INVARIANTS`] and then the scenario's
    /// own, broken as `own` says; and the cases reached, `cases` naming
    /// those required out of `all`.
    pub fn seen(&self, own: &[bool], cases: &[&str], all: &[&str]) -> Seen {
        let w = &self.world;
        let common = [
            w.io.torn,
            self.wrong,
            w.broken.is_some(),
            w.unowned != 0,
            w.stuck,
            self.left,
        ];
        let mut seen = Seen::new().settled(self.ended && !w.stuck);
        let broken = common.iter().chain(own).enumerate();
        for (i, _) in broken.filter(|(_, b)| **b) {
            seen = seen.broken(i);
        }
        for (local, name) in cases.iter().enumerate() {
            let case = all.iter().position(|c| c == name).expect("a case");
            if self.cases & (1 << case) != 0 {
                seen = seen.reached(local);
            }
        }
        seen
    }
}
