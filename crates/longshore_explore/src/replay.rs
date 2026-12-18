// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A state of an exploration, and how a list of answers becomes one: the
//! real code is replayed from a fresh world with the scripted chooser.

use super::scenario::{Scenario, Seen, Stepped};
use core::hash::{Hash, Hasher};
use longshore_common::digest::Digester;
use longshore_sim::choose::{Chooser, Decision, Script};

/// Where a run stands after a list of answers.
///
/// It is the digest of the last quiet point, the answers given since, the
/// decision that is asked next, and what was seen after the last answer.
/// Two states that agree on these behave alike, whatever list reached them,
/// so these are all that is hashed: stateright merges states by that hash.
#[derive(Clone, Debug)]
pub struct State {
    path: Vec<u16>,
    at: usize,
    quiet: u128,
    since: Vec<u16>,
    next: Option<Decision>,
    seen: Seen,
}

impl State {
    /// Every answer from the start.
    pub fn path(&self) -> &[u16] {
        &self.path
    }

    /// How many of them the last quiet point had used.
    pub fn at(&self) -> usize {
        self.at
    }

    /// The digest of the last quiet point.
    pub fn quiet(&self) -> u128 {
        self.quiet
    }

    /// The decision asked next; `None` when the run is over.
    pub fn next(&self) -> Option<Decision> {
        self.next
    }

    /// What was seen after the last answer.
    pub fn seen(&self) -> Seen {
        self.seen
    }
}

impl Hash for State {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.quiet.hash(h);
        self.since.hash(h);
        self.next.hash(h);
        self.seen.hash(h);
    }
}

impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        (self.quiet, &self.since, self.next, self.seen)
            == (other.quiet, &other.since, other.next, other.seen)
    }
}

fn digest<S: Scenario>(scenario: &S, run: &S::Run) -> u128 {
    let mut d = Digester::new();
    scenario.digest(run, &mut d);
    d.digest()
}

fn script<'r, S: Scenario>(scenario: &S, run: &'r S::Run) -> &'r Script {
    let s = scenario
        .chooser(run)
        .script()
        .expect("an exploration's world asks a scripted chooser");
    kept_to(s);
    s
}

/// Abort if `script` gave an answer out of range for the decision it was
/// given to: the run differs from the one that made the list, and what it
/// does from there on belongs to no state of the exploration.
///
/// # Panics
///
/// If it did.
pub(crate) fn kept_to(script: &Script) {
    let at = script.departed().unwrap_or_default();
    assert!(
        script.departed().is_none(),
        "answer {} at {at} is out of range for {:?}: the run differs from the one that made the list",
        script.given()[at],
        script.asked()[at],
    );
}

/// The state that `path` leads to.
///
/// The run is stepped until it asks a decision past the end of `path`, ends,
/// breaks an invariant, comes back to a quiet point it passed, or reaches
/// its bound on steps. What is seen at quiet points after the last answer
/// belongs to this state; earlier ones belong to the states before it.
pub fn replay<S: Scenario>(scenario: &S, path: &[u16]) -> State {
    let bounds = scenario.bounds();
    let mut run = scenario.build(Chooser::scripted(bounds.script(path)));
    let mut quiets = vec![digest(scenario, &run)];
    let mut at = 0;
    let mut seen = if path.is_empty() {
        scenario.seen(&run)
    } else {
        Seen::new()
    };
    let mut steps = 0;
    let state = |used: usize, last, asked, saw| State {
        path: path.to_vec(),
        at: used,
        quiet: last,
        since: path[used..].to_vec(),
        next: asked,
        seen: saw,
    };
    loop {
        let quiet = quiets[quiets.len() - 1];
        if seen.broken_bits() != 0 {
            return state(at, quiet, None, seen);
        }
        if steps >= bounds.steps_max() {
            return state(at, quiet, None, seen.cut_off());
        }
        let stepped = scenario.step(&mut run);
        let s = script(scenario, &run);
        if s.overrun() {
            return state(at, quiet, s.next(), seen);
        }
        steps += 1;
        at = s.used();
        let here = digest(scenario, &run);
        if at == path.len() {
            seen = seen.then(scenario.seen(&run));
        }
        let cycle = !bounds.allows_repeats() && quiets.contains(&here);
        quiets.push(here);
        if cycle {
            return state(at, here, None, seen.cycled());
        }
        if stepped == Stepped::Ended {
            return state(at, here, None, seen);
        }
    }
}

/// The digest of the last quiet point a run passes before it asks a
/// decision past `prefix` (its merge point), then the next `count` quiet
/// points: each one's digest and what was seen there. Past the end of
/// `prefix` the answers come from the sequence `beyond` gives, or are all
/// 0. The bound on steps is not applied: two lists merged at one point may
/// have taken different numbers of steps to get there, and are compared on
/// what follows it.
pub fn follow<S: Scenario>(
    scenario: &S,
    prefix: &[u16],
    beyond: Option<u64>,
    count: u32,
) -> (u128, Vec<(u128, Seen)>) {
    let bounds = scenario.bounds();
    let mut chooser = bounds.script(prefix);
    if let Some(seed) = beyond {
        chooser = chooser.beyond(seed);
    }
    let mut run = scenario.build(Chooser::scripted(chooser));
    let mut merge = digest(scenario, &run);
    let mut after = Vec::new();
    // The merge point lies within the bound on steps, as the list reached
    // it in an exploration; what follows has `count` quiet points.
    let most = u64::from(bounds.steps_max()) + u64::from(count);
    let mut steps = 0u64;
    while after.len() < count as usize && steps < most {
        let stepped = scenario.step(&mut run);
        steps += 1;
        let s = script(scenario, &run);
        let point = (digest(scenario, &run), scenario.seen(&run));
        if s.past() == 0 && !s.overrun() {
            merge = point.0;
        } else {
            after.push(point);
        }
        if stepped == Stepped::Ended {
            break;
        }
    }
    (merge, after)
}
