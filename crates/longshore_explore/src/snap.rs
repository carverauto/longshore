// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The explorer that walks the tree of runs on one live world, and goes
//! back by putting a copy of it in place.
//!
//! The world lives in the thread's arena ([`super::arena`]), a megabyte or
//! so: a copy of it is the whole world, cheaper to take and to put back
//! than a process is to fork, and far cheaper than building the world again
//! and replaying a list of answers from its start. A decision asked during
//! a step is answered 0 at once, and its other answers wait: when the walk
//! below has ended, the world at the quiet point before the step is put
//! back and that one step is run again, the answers it gave before the
//! decision replayed, then the next answer.
//!
//! Most quiet points have no decision with answers left after them, so a
//! quiet point is not copied when it is reached. A decision with answers
//! left waits on the nearest copy below it; when the walk first comes back
//! to it, that copy is put back and the steps from there are run again,
//! answering as the walk did, which copies its quiet point and those of the
//! other decisions waiting on the same copy on the way. Each step the walk
//! took is run again at most once for this.
//!
//! States, merging and the merge audit are the replaying explorer's: a
//! merge is checked against what the walk recorded from the state merged
//! with, or else both lists are followed past their quiet point in each
//! audit run and must do the same ([`audit`]).
//!
//! Unix only, for its arena; the explorer used in every binary whose global
//! allocator is [`super::arena::Arena`].

mod audit;
mod walk;

use super::arena;
use super::model::{FINISHED, NO_CYCLE, SETTLED};
use super::replay::kept_to;
use super::run::{shortest, Failure, Limit, Report};
use super::scenario::{Scenario, Seen, Stepped};
use audit::{Check, Follow};
use core::cell::Cell;
use longshore_common::digest::Digester;
use longshore_sim::choose::{Chooser, Decision};
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};
use walk::{branch, run};

/// Where the walk stood at a quiet point.
#[derive(Clone, Copy)]
struct Pos {
    path: usize,
    quiets: usize,
    quiet: u128,
    seen: Seen,
    steps: u32,
}

/// A copy of the world at a quiet point, and how many decisions after it
/// still have answers to try.
struct Snapshot {
    bytes: Vec<u8>,
    pos: Pos,
    refs: u32,
}

/// A decision with answers still to try: the copy of the quiet point before
/// its step, the answers the step gave before it, how many it has, and the
/// next to try.
struct Frame {
    /// The fingerprint of the state that asked the decision.
    key: u64,
    /// The copy of its quiet point, or, while `lead`, the copy below it
    /// that its quiet point is brought back from by running the steps
    /// between them again.
    snap: usize,
    lead: bool,
    /// Where the walk stood at its quiet point.
    q: Pos,
    before: Vec<u16>,
    answers: u16,
    next: u16,
}

/// The key of a quiet point in the audit's record of first lists.
fn quiet_key(quiet: u128) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    quiet.hash(&mut h);
    h.finish()
}

/// A state's fingerprint: the replaying explorer's identity of a state,
/// with the faults and departures still allowed.
fn key(
    quiet: u128,
    since: &[u16],
    next: Option<Decision>,
    seen: Seen,
    left: (u32, Option<u32>),
) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    quiet.hash(&mut h);
    since.hash(&mut h);
    next.hash(&mut h);
    seen.hash(&mut h);
    left.hash(&mut h);
    h.finish()
}

/// What the first list to reach a quiet point did next, in each run.
struct First {
    prefix: Vec<u16>,
    audited: bool,
}

enum Found {
    Broken(usize),
    Panicked,
    Audit(String),
}

struct Explore {
    visited: HashMap<u64, u64>,
    firsts: HashMap<u64, First>,
    states: u64,
    generated: u64,
    deepest: u64,
    audits: u64,
    reached: u64,
    found: Option<(Found, Vec<u16>)>,
    stop: Option<Limit>,
    frames: Vec<Frame>,
    snaps: Vec<Snapshot>,
    pool: Vec<Vec<u8>>,
    resumed: Option<usize>,
    /// The copy of the quiet point the walk is stepping from, if it has
    /// one, and where the walk stood there.
    cur: Option<usize>,
    cur_q: Pos,
    queue: VecDeque<u16>,
    /// Answers for a world built again to bring a first list back to its
    /// quiet point for the audit: given without touching the walk.
    replay: Option<VecDeque<u16>>,
    dead: bool,
    audit_due: bool,
    follow: Option<Follow>,
    /// Each state's successor by each answer, as the walk found them: the
    /// record the merge audit checks a merged list against.
    succ: HashMap<(u64, u16), u64>,
    /// The state last visited and the answer it was given, whose successor
    /// the next visit is.
    parent: Option<(u64, u16)>,
    /// The fingerprint of the last state visited.
    last_key: u64,
    /// The state at the first decision after the quiet point being audited.
    due_key: u64,
    check: Option<Check>,
    /// Merges checked against the record, and those that needed both lists
    /// followed because the record had no step for them.
    checked: u64,
    unrecorded: u64,
    quiet: u128,
    quiets: Vec<u128>,
    since: Vec<u16>,
    path: Vec<u16>,
    seen: Seen,
    steps: u32,
    start: Instant,
    limit: Duration,
    states_max: u64,
    steps_max: u32,
    repeats: bool,
    invariants: usize,
    audit_runs: u32,
    audit_steps: u32,
    bytes_most: usize,
    snaps_taken: u64,
    snap_bytes: u64,
    /// The world is being built: a decision asked now waits on building
    /// it again, as there is no quiet point before it to copy.
    building: bool,
}

/// The `snap` of a frame whose decision was asked while the world was
/// being built.
const BUILD: usize = usize::MAX;

/// Build the world in the emptied arena, its slot first, so that every
/// build of it lands at the same address whatever the build allocates.
fn build<S: Scenario>(scenario: &S) -> *mut S::Run {
    arena::reset();
    let script = scenario.bounds().script(&[]).branching(branch);
    arena::on(|| {
        let slot = Box::into_raw(Box::<S::Run>::new_uninit()).cast::<S::Run>();
        // SAFETY: a fresh allocation of the world's layout, written once.
        unsafe { slot.write(scenario.build(Chooser::scripted(script))) };
        slot
    })
}

thread_local! {
    static EXPLORE: Cell<*mut Explore> = const { Cell::new(core::ptr::null_mut()) };
}

fn here() -> &'static mut Explore {
    // SAFETY: set by `check` on this thread for the run of one exploration,
    // to an explorer that outlives it; used only between steps and in the
    // hook, never two at once.
    unsafe { &mut *EXPLORE.with(Cell::get) }
}

/// Explore `scenario` by walking its tree on one world kept in the arena:
/// the same report and failures as the replaying explorer.
pub fn check<S: Scenario>(scenario: &S) -> Result<Report, Failure> {
    let bounds = scenario.bounds();
    let mut explore = Explore {
        visited: HashMap::with_capacity(1 << 16),
        firsts: HashMap::with_capacity(1 << 14),
        states: 0,
        generated: 0,
        deepest: 0,
        audits: 0,
        reached: 0,
        found: None,
        stop: None,
        frames: Vec::new(),
        snaps: Vec::new(),
        pool: Vec::new(),
        resumed: None,
        cur: None,
        cur_q: Pos {
            path: 0,
            quiets: 0,
            quiet: 0,
            seen: Seen::new(),
            steps: 0,
        },
        queue: VecDeque::new(),
        replay: None,
        dead: false,
        audit_due: false,
        follow: None,
        succ: HashMap::with_capacity(1 << 16),
        parent: None,
        last_key: 0,
        due_key: 0,
        check: None,
        checked: 0,
        unrecorded: 0,
        quiet: 0,
        quiets: Vec::with_capacity(bounds.steps_max() as usize + 1),
        since: Vec::new(),
        path: Vec::new(),
        seen: Seen::new(),
        steps: 0,
        start: Instant::now(),
        limit: bounds.time_limit(),
        states_max: bounds.states_max() as u64,
        steps_max: bounds.steps_max(),
        repeats: bounds.allows_repeats(),
        invariants: scenario.invariants().len(),
        audit_runs: bounds.audit_runs(),
        audit_steps: bounds.audit_steps(),
        bytes_most: 0,
        snaps_taken: 0,
        snap_bytes: 0,
        building: false,
    };
    EXPLORE.with(|e| e.set(&mut explore));
    let walked = catch_unwind(AssertUnwindSafe(|| run(scenario)));
    let done = here();
    if walked.is_err() && done.found.is_none() {
        done.found = Some((Found::Panicked, done.path.clone()));
    }
    EXPLORE.with(|e| e.set(core::ptr::null_mut()));
    judge(scenario, done)
}

fn judge<S: Scenario>(scenario: &S, e: &Explore) -> Result<Report, Failure> {
    let report = Report {
        states: e.states as usize,
        generated: e.generated as usize,
        deepest: e.deepest as usize,
        elapsed: e.start.elapsed(),
        bounds: scenario.bounds(),
        sampled: false,
    };
    println!(
        "explore: snapshots, {report}; {} merges audited of {} quiet points recorded, {} \
         against the walk's record and {} by following both lists; world {} KiB; {} copies, {} MiB",
        e.audits,
        e.firsts.len(),
        e.checked,
        e.unrecorded,
        e.bytes_most / 1024,
        e.snaps_taken,
        e.snap_bytes >> 20
    );
    if let Some((found, answers)) = &e.found {
        return Err(match found {
            Found::Audit(text) => Failure::Audit(vec![text.clone()]),
            Found::Panicked => Failure::Broken {
                property: "the code under test did not panic",
                answers: answers.clone(),
            },
            Found::Broken(i) => {
                let mut names = vec![FINISHED, NO_CYCLE, SETTLED];
                names.extend_from_slice(scenario.invariants());
                let property = names[*i];
                let shortest = shortest(scenario, property);
                Failure::Broken {
                    property,
                    answers: if shortest.is_empty() {
                        answers.clone()
                    } else {
                        shortest
                    },
                }
            }
        });
    }
    if let Some(limit) = e.stop {
        return Err(Failure::NotCovered {
            states: report.states,
            generated: report.generated,
            limit,
        });
    }
    for (i, case) in scenario.cases().iter().enumerate() {
        if e.reached & (1 << i) == 0 {
            return Err(Failure::NeverReached(case));
        }
    }
    Ok(report)
}

fn digest<S: Scenario>(scenario: &S, world: *mut S::Run) -> u128 {
    // SAFETY: the world in the arena, not being stepped.
    let run = unsafe { &*world };
    // Outside the arena: neither the digest's temporaries nor what it keeps
    // between quiet points belong to the world.
    let mut d = Digester::new();
    scenario.digest(run, &mut d);
    d.digest()
}

fn seen_of<S: Scenario>(scenario: &S, world: *mut S::Run) -> Seen {
    // SAFETY: as for `digest`; outside the arena, as it is.
    scenario.seen(unsafe { &*world })
}

fn step<S: Scenario>(scenario: &S, world: *mut S::Run) -> Stepped {
    // SAFETY: the world in the arena; the hook it calls touches only the
    // explorer.
    let stepped = arena::on(|| scenario.step(unsafe { &mut *world }));
    // SAFETY: as for `digest`.
    if let Some(s) = scenario.chooser(unsafe { &*world }).script() {
        kept_to(s);
    }
    stepped
}

fn left<S: Scenario>(scenario: &S, world: *mut S::Run) -> (u32, Option<u32>) {
    // SAFETY: as for `digest`.
    scenario
        .chooser(unsafe { &*world })
        .script()
        .map_or((0, None), |s| (s.faults_left(), s.orders_left()))
}
