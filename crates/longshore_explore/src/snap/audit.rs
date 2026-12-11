// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The merge audit, which steps the world, during which the chooser's hook
//! takes the explorer: none of these holds a reference to it across a step,
//! and each takes it afresh with `here()` after one.

use super::super::replay::follow;
use super::super::scenario::{Scenario, Seen, Stepped};
use super::{
    arena, build, digest, here, key, left, quiet_key, seen_of, step, Explore, First, Found, Pos,
};
use longshore_common::sim::choose::Decision;
use longshore_common::sim::digest::Digester;
use longshore_common::sim::prng::Prng;
use std::collections::{HashMap, VecDeque};

/// A list followed past a quiet point for the merge audit.
pub(super) struct Follow {
    seeded: Option<Prng>,
}

/// A list followed past a quiet point for the merge audit and checked,
/// state by state, against what the walk recorded from the state it merged
/// with: the walk went on from that one with every answer, so where the two
/// worlds are alike, each state this list reaches is the one recorded.
pub(super) struct Check {
    seeded: Option<Prng>,
    /// The merged state, and the state last reached with the answer given.
    start: u64,
    prev: Option<(u64, u16)>,
    verdict: Verdict,
    quiet: u128,
    since: Vec<u16>,
    seen: Seen,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Every state so far is the one recorded.
    Same,
    /// A state differs from the one recorded: the merge was unsound.
    Differs,
    /// The walk recorded nothing for a step this list took.
    Unknown,
}

impl Check {
    fn answer(&mut self) -> impl FnMut(Decision) -> u16 + '_ {
        |decision| match self.seeded.as_mut() {
            Some(rng) => rng.below(u64::from(decision.answers())) as u16,
            None => 0,
        }
    }

    /// Answer a decision the checked list asks, at the state it is in.
    pub(super) fn decide(
        &mut self,
        decision: Decision,
        left: (u32, Option<u32>),
        succ: &HashMap<(u64, u16), u64>,
    ) -> u16 {
        let k = key(self.quiet, &self.since, Some(decision), self.seen, left);
        self.reached(k, succ);
        let answer = self.answer()(decision);
        self.since.push(answer);
        self.seen = Seen::new();
        self.prev = Some((k, answer));
        answer
    }

    /// The state with fingerprint `key` was reached: is it the one
    /// recorded?
    fn reached(&mut self, key: u64, succ: &HashMap<(u64, u16), u64>) {
        if self.verdict != Verdict::Same {
            return;
        }
        self.verdict = match self.prev {
            None if key == self.start => Verdict::Same,
            None => Verdict::Differs,
            Some(edge) => match succ.get(&edge) {
                Some(recorded) if *recorded == key => Verdict::Same,
                Some(_) => Verdict::Differs,
                None => Verdict::Unknown,
            },
        };
    }
}

impl Follow {
    pub(super) fn answer(&mut self, decision: Decision) -> u16 {
        match self.seeded.as_mut() {
            Some(rng) => rng.below(u64::from(decision.answers())) as u16,
            None => 0,
        }
    }
}

/// The merge audit of a quiet point: the one the world is at when `live`,
/// else the one the walk just stepped from, copied before the step since
/// its audit was due. The first list to reach a quiet point is kept, and
/// nothing more. The first other list to reach it is checked against what
/// the walk recorded from the state it merged with, or followed past it in
/// each audit run, from the copy; the first list's world is then built
/// again in the arena and brought to the point by its answers, followed the
/// same way, and must do the same. A quiet point no other list reaches
/// costs nothing.
pub(super) fn audit<S: Scenario>(scenario: &S, world: *mut S::Run, live: bool) {
    let e = here();
    let pos = if live { e.pos() } else { e.cur_q };
    let prefix = e.path[..pos.path].to_vec();
    let Some(first) = due(e, pos.quiet, &prefix) else {
        return;
    };
    e.audits += 1;
    let copy = if live {
        None
    } else {
        Some(
            e.cur
                .expect("a quiet point whose audit is due is copied before its step"),
        )
    };
    let bytes = match copy {
        Some(s) => core::mem::take(&mut e.snaps[s].bytes),
        None => {
            let mut bytes = e.pool.pop().unwrap_or_default();
            arena::save(&mut bytes);
            bytes
        }
    };
    // A merge at a decision is checked against what the walk recorded from
    // the state it merged with; only where the record has no step for it
    // are both lists followed, the first rebuilt by its answers.
    let verdict = if live {
        Verdict::Unknown
    } else {
        check_against_record(scenario, world, &bytes, pos)
    };
    let followed = match verdict {
        Verdict::Same => None,
        // The record differs: the two lists are followed below only to
        // describe how.
        Verdict::Differs => Some((Vec::new(), false)),
        Verdict::Unknown => {
            here().unrecorded += 1;
            Some((follow_all(scenario, world, &bytes, pos), true))
        }
    };
    match copy {
        Some(s) => here().snaps[s].bytes = bytes,
        None => here().pool.push(bytes),
    }
    let Some((mine, theirs)) = followed else {
        here().checked += 1;
        return;
    };
    let theirs = if theirs {
        follow_first(scenario, &first, pos)
    } else {
        None
    };
    if theirs.as_ref() != Some(&mine) {
        let text = describe(scenario, &first, &prefix).unwrap_or_else(|| {
            format!(
                "the lists {first:?} and {prefix:?} reach one digest but differ when both \
                 are continued past it"
            )
        });
        here().found = Some((Found::Audit(text), prefix));
    }
}

/// The first list to reach the quiet point `quiet`, if this other list,
/// `prefix`, is the first other one to reach it, which is then audited;
/// else nothing, and the first list is kept if it is the first.
fn due(e: &mut Explore, quiet: u128, prefix: &[u16]) -> Option<Vec<u16>> {
    match e.firsts.get_mut(&quiet_key(quiet)) {
        None => {
            let _: Option<First> = e.firsts.insert(
                quiet_key(quiet),
                First {
                    prefix: prefix.to_vec(),
                    audited: false,
                },
            );
            None
        }
        Some(f) if f.audited || f.prefix == prefix => None,
        Some(f) => {
            f.audited = true;
            Some(f.prefix.clone())
        }
    }
}

/// Follow the list that merged at quiet point `q`, copied in `at_q`, past
/// it in each audit run, and check each state it reaches against the walk's
/// record of the state it merged with: the same answers from that state led
/// to recorded states, and a sound merge leads this list to the same ones.
/// Then put the world back as it was.
fn check_against_record<S: Scenario>(
    scenario: &S,
    world: *mut S::Run,
    at_q: &[u8],
    q: Pos,
) -> Verdict {
    let mut stash = here().pool.pop().unwrap_or_default();
    arena::save(&mut stash);
    let (runs, audit_steps, steps_max, repeats, start) = {
        let e = here();
        (
            e.audit_runs,
            e.audit_steps,
            e.steps_max,
            e.repeats,
            e.due_key,
        )
    };
    let quiets: Vec<u128> = here().quiets[..q.quiets].to_vec();
    let mut verdict = Verdict::Same;
    for run in 0..runs {
        arena::restore(at_q);
        here().check = Some(Check {
            seeded: (run > 0).then(|| Prng::new(u64::from(run))),
            start,
            prev: None,
            verdict: Verdict::Same,
            quiet: q.quiet,
            since: Vec::new(),
            seen: q.seen,
        });
        let limits = (audit_steps, steps_max, repeats);
        check_run(scenario, world, quiets.clone(), q.steps, limits);
        let run_verdict = here().check.take().expect("checking").verdict;
        match run_verdict {
            Verdict::Same => {}
            Verdict::Differs => {
                verdict = Verdict::Differs;
                break;
            }
            Verdict::Unknown => verdict = Verdict::Unknown,
        }
    }
    arena::restore(&stash);
    here().pool.push(stash);
    verdict
}

/// One run of `check_against_record`, from the quiet point the world is
/// at, `steps` into its list, with the quiet points before it: step by
/// step until a state differs from the record, the run stops as the walk's
/// would, or it has gone `audit_steps` quiet points.
fn check_run<S: Scenario>(
    scenario: &S,
    world: *mut S::Run,
    mut quiets: Vec<u128>,
    mut steps: u32,
    (audit_steps, steps_max, repeats): (u32, u32, bool),
) {
    let mut points = 0u32;
    loop {
        let c = here().check.as_ref().expect("checking");
        if c.verdict != Verdict::Same {
            return;
        }
        // A run that stops here ends in a state of its own, as the walk's
        // does.
        if c.seen.broken_bits() != 0 || steps >= steps_max {
            let seen = if c.seen.broken_bits() == 0 {
                c.seen.cut_off()
            } else {
                c.seen
            };
            let k = key(c.quiet, &[], None, seen, left(scenario, world));
            let e = here();
            e.check.as_mut().expect("checking").reached(k, &e.succ);
            return;
        }
        if points >= audit_steps {
            return;
        }
        let stepped = step(scenario, world);
        let at = digest(scenario, world);
        let seen_now = seen_of(scenario, world);
        steps += 1;
        points += 1;
        let cycle = !repeats && quiets.contains(&at);
        quiets.push(at);
        let checked = here().check.as_mut().expect("checking");
        checked.quiet = at;
        checked.since.clear();
        checked.seen = checked.seen.then(seen_now);
        if cycle || stepped == Stepped::Ended {
            let seen = if cycle {
                checked.seen.cycled()
            } else {
                checked.seen
            };
            let k = key(at, &[], None, seen, left(scenario, world));
            let e = here();
            e.check.as_mut().expect("checking").reached(k, &e.succ);
            return;
        }
    }
}

/// Build the first list's world again in the arena, bring it to its quiet
/// point `q` by its answers, and follow it from there; then put the current
/// world back. `None` if its answers do not bring it there.
fn follow_first<S: Scenario>(scenario: &S, first: &[u16], q: Pos) -> Option<Vec<u128>> {
    let mut stash = here().pool.pop().unwrap_or_default();
    arena::save(&mut stash);
    here().replay = Some(first.iter().copied().collect());
    let again = build(scenario);
    let steps_max = here().steps_max;
    let consumed = || here().replay.as_ref().is_some_and(VecDeque::is_empty);
    let mut steps = 0u32;
    let mut at = digest(scenario, again);
    let reached = loop {
        if consumed() && at == q.quiet {
            break true;
        }
        if steps > steps_max {
            break false;
        }
        let stepped = step(scenario, again);
        steps += 1;
        if consumed() {
            at = digest(scenario, again);
        }
        if stepped == Stepped::Ended && at != q.quiet {
            break false;
        }
    };
    here().replay = None;
    let runs = reached.then(|| {
        let mut there = here().pool.pop().unwrap_or_default();
        arena::save(&mut there);
        let runs = follow_all(scenario, again, &there, q);
        here().pool.push(there);
        runs
    });
    arena::restore(&stash);
    here().pool.push(stash);
    runs
}

/// Follow the list that reached the quiet point `q`, copied in `at_q`, past
/// it in each audit run, from that copy; then put the world back as it was.
/// What each run saw next.
fn follow_all<S: Scenario>(scenario: &S, world: *mut S::Run, at_q: &[u8], q: Pos) -> Vec<u128> {
    let mut stash = here().pool.pop().unwrap_or_default();
    arena::save(&mut stash);
    let (runs_n, audit_steps, steps_max) = {
        let e = here();
        (e.audit_runs, e.audit_steps, e.steps_max)
    };
    let mut runs = Vec::with_capacity(runs_n as usize);
    for run in 0..runs_n {
        arena::restore(at_q);
        here().follow = Some(Follow {
            seeded: (run > 0).then(|| Prng::new(u64::from(run))),
        });
        let mut after = Digester::new();
        after.add(&q.quiet);
        let most = q.steps + steps_max + audit_steps;
        let (mut points, mut steps) = (0u32, q.steps);
        while points < audit_steps && steps < most {
            let stepped = step(scenario, world);
            steps += 1;
            after.add(&digest(scenario, world));
            after.add(&seen_of(scenario, world));
            points += 1;
            if stepped == Stepped::Ended {
                break;
            }
        }
        after.add(&points);
        runs.push(after.digest());
    }
    here().follow = None;
    arena::restore(&stash);
    here().pool.push(stash);
    runs
}

/// The merge audit of two lists of answers that reached one quiet point,
/// as the replaying explorer makes it: each is continued past it, first
/// with every later answer 0, then with seeded answers, and what follows
/// must be the same. A description of the difference if there is one.
pub(super) fn describe<S: Scenario>(scenario: &S, first: &[u16], then: &[u16]) -> Option<String> {
    let bounds = scenario.bounds();
    for run in 0..bounds.audit_runs() {
        let beyond = (run > 0).then_some(u64::from(run));
        let steps = bounds.audit_steps();
        let (merge_a, a) = follow(scenario, first, beyond, steps);
        let (merge_b, b) = follow(scenario, then, beyond, steps);
        if (merge_a, &a) != (merge_b, &b) {
            let differ = a
                .iter()
                .zip(&b)
                .position(|(x, y)| x != y)
                .unwrap_or(a.len().min(b.len()));
            return Some(format!(
                "the lists {first:?} and {then:?} reach one digest but differ {differ} quiet \
                 points later when both are continued with {} (merge points {merge_a:#x}, \
                 {merge_b:#x}; {} and {} quiet points followed)",
                beyond.map_or("zeros".to_string(), |s| format!("answers seeded {s}")),
                a.len(),
                b.len(),
            ));
        }
    }
    None
}
