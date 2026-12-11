// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What an exploration explores: the real code, stepped by a driver whose
//! every decision is asked of a scripted chooser.

use longshore_common::sim::choose::Chooser;
use longshore_common::sim::digest::Digester;
use std::time::Duration;

/// The most invariants, and the most coverage cases, one scenario names.
pub const MOST: usize = 16;

/// What a step of the driver came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stepped {
    /// There is more to do.
    Going,
    /// The scenario is over.
    Ended,
}

/// What a scenario sees at a quiet point, between two steps: which of its
/// invariants are broken, which of its coverage cases the step reached, and
/// whether everything it started has finished. The explorer adds whether a
/// run was cut off at its bound on steps or came back to a state it had
/// already passed through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Seen {
    broken: u16,
    reached: u16,
    settled: bool,
    cut: bool,
    cycle: bool,
}

impl Seen {
    /// Nothing broken, nothing reached, not settled.
    pub const fn new() -> Seen {
        Seen {
            broken: 0,
            reached: 0,
            settled: false,
            cut: false,
            cycle: false,
        }
    }

    /// Invariant `i` (an index into [`Scenario::invariants`]) is broken.
    #[must_use]
    pub fn broken(mut self, i: usize) -> Seen {
        assert!(i < MOST, "invariant {i}: at most {MOST}");
        self.broken |= 1 << i;
        self
    }

    /// Coverage case `i` (an index into [`Scenario::cases`]) was reached.
    #[must_use]
    pub fn reached(mut self, i: usize) -> Seen {
        assert!(i < MOST, "case {i}: at most {MOST}");
        self.reached |= 1 << i;
        self
    }

    /// Whether everything the scenario started has finished: no operation
    /// pending, every call answered.
    #[must_use]
    pub fn settled(mut self, settled: bool) -> Seen {
        self.settled = settled;
        self
    }

    /// The broken invariants, one bit each.
    pub fn broken_bits(self) -> u16 {
        self.broken
    }

    /// The cases reached, one bit each.
    pub fn reached_bits(self) -> u16 {
        self.reached
    }

    /// Whether everything had finished.
    pub fn is_settled(self) -> bool {
        self.settled
    }

    /// Whether the run was cut off at its bound on steps.
    pub fn is_cut(self) -> bool {
        self.cut
    }

    /// Whether the run came back to a state it had passed through.
    pub fn is_cycle(self) -> bool {
        self.cycle
    }

    pub(super) fn cut_off(mut self) -> Seen {
        self.cut = true;
        self
    }

    pub(super) fn cycled(mut self) -> Seen {
        self.cycle = true;
        self
    }

    /// `later` seen after `self` within one state: what either reached or
    /// broke, and whether the later one has settled.
    pub(super) fn then(self, later: Seen) -> Seen {
        Seen {
            broken: self.broken | later.broken,
            reached: self.reached | later.reached,
            settled: later.settled,
            cut: self.cut | later.cut,
            cycle: self.cycle | later.cycle,
        }
    }
}

/// A piece of real code to explore, and the driver that steps it.
pub trait Scenario: Clone + Send + Sync + 'static {
    /// The world of one run: the simulator, the code under test, the
    /// driver's bookkeeping.
    type Run;

    /// A fresh world whose every decision is asked of `chooser`.
    fn build(&self, chooser: Chooser) -> Self::Run;

    /// The chooser the world asks.
    fn chooser<'r>(&self, run: &'r Self::Run) -> &'r Chooser;

    /// One step of the driver: one call, one tick with its completions
    /// handed out, or one move of time.
    fn step(&self, run: &mut Self::Run) -> Stepped;

    /// Everything in the world that can change what it does next.
    fn digest(&self, run: &Self::Run, d: &mut Digester);

    /// The invariants and cases at a quiet point.
    fn seen(&self, run: &Self::Run) -> Seen;

    /// The invariants' names, by index.
    fn invariants(&self) -> &'static [&'static str];

    /// The coverage cases' names, by index: each must be reached.
    fn cases(&self) -> &'static [&'static str];

    /// How far to look.
    fn bounds(&self) -> Bounds;

    /// Whether all of a run's world lives in memory the Rust allocator
    /// gives, so that the explorer can keep it in an arena and go back by
    /// putting a copy of the arena in place. Not so for a world that holds
    /// memory C code allocates for itself, such as AWS-LC's key exchanges
    /// in a TLS handshake: a copy put back would leave that memory out of
    /// step, and such a world is replayed from the start instead.
    fn in_arena(&self) -> bool {
        true
    }
}

/// How far an exploration looks, and how hard it checks its merges.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    faults: u32,
    steps: u32,
    timeout: Duration,
    states: usize,
    threads: usize,
    audit_runs: u32,
    audit_steps: u32,
    sampling: bool,
    orders: Option<u32>,
    repeats: bool,
    usual: &'static [longshore_common::sim::choose::Kind],
}

impl Default for Bounds {
    fn default() -> Self {
        Self::new()
    }
}

impl Bounds {
    /// Two faults, a thousand steps, a minute, ten million states, every
    /// core, four audit runs of 32 steps each, exhaustive.
    pub fn new() -> Bounds {
        Bounds {
            faults: 2,
            steps: 1_000,
            timeout: Duration::from_secs(60),
            states: 10_000_000,
            threads: std::thread::available_parallelism().map_or(1, usize::from),
            audit_runs: 4,
            audit_steps: 32,
            sampling: false,
            orders: None,
            repeats: false,
            usual: &[],
        }
    }

    /// Draws of these kinds take their usual outcome without being asked
    /// (`Script::usual`): what the simulator does on its own, such as how a
    /// card cuts its pages, is left at its common course.
    #[must_use]
    pub fn usual(mut self, kinds: &'static [longshore_common::sim::choose::Kind]) -> Bounds {
        self.usual = kinds;
        self
    }

    /// A run may come back to a state it passed without failing: for a
    /// scenario whose driver chooses each call, where a call that changes
    /// nothing (a poll still pending, a receive from an empty queue) is a
    /// merge, not a livelock. The bound on steps still ends a run that
    /// never does.
    #[must_use]
    pub fn repeats_allowed(mut self) -> Bounds {
        self.repeats = true;
        self
    }

    /// Whether a run may come back to a state it passed.
    pub fn allows_repeats(&self) -> bool {
        self.repeats
    }

    /// At most `orders` departures from the first order of completions in
    /// a run: a preemption bound.
    #[must_use]
    pub fn orders(mut self, orders: u32) -> Bounds {
        self.orders = Some(orders);
        self
    }

    /// The bound on departures from the first order of completions, if any.
    pub fn order_budget(&self) -> Option<u32> {
        self.orders
    }

    /// The script a run of these bounds answers from.
    pub fn script(&self, answers: &[u16]) -> longshore_common::sim::choose::Script {
        let mut script = longshore_common::sim::choose::Script::new(answers, self.faults);
        for kind in self.usual {
            script = script.usual(*kind);
        }
        match self.orders {
            Some(n) => script.orders(n),
            None => script,
        }
    }

    /// At most `faults` faults in a run.
    #[must_use]
    pub fn faults(mut self, faults: u32) -> Bounds {
        self.faults = faults;
        self
    }

    /// A run that has not ended after `steps` steps fails.
    #[must_use]
    pub fn steps(mut self, steps: u32) -> Bounds {
        self.steps = steps;
        self
    }

    /// An exploration not finished after `timeout` fails.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Bounds {
        self.timeout = timeout;
        self
    }

    /// An exploration not finished after `states` states fails. Stateright
    /// counts every state it generates, those it merges away included, so
    /// this bounds the work, not the distinct states.
    #[must_use]
    pub fn states(mut self, states: usize) -> Bounds {
        self.states = states;
        self
    }

    /// Explore on `threads` threads.
    #[must_use]
    pub fn threads(mut self, threads: usize) -> Bounds {
        self.threads = threads.max(1);
        self
    }

    /// Audit each first merge with `runs` runs of `steps` steps.
    #[must_use]
    pub fn audit(mut self, runs: u32, steps: u32) -> Bounds {
        (self.audit_runs, self.audit_steps) = (runs, steps);
        self
    }

    /// Sample random runs instead of visiting every state: for a space too
    /// large to cover, and said so in the report.
    #[must_use]
    pub fn sampling(mut self) -> Bounds {
        self.sampling = true;
        self
    }

    /// The most faults in a run.
    pub fn fault_budget(&self) -> u32 {
        self.faults
    }

    /// The most steps in a run.
    pub fn steps_max(&self) -> u32 {
        self.steps
    }

    /// The time the exploration may take: its bound, times the whole
    /// number in `LONGSHORE_EXPLORE_TIME_SCALE` if that is set, for a
    /// machine slower than the ones the bounds were set on (CI's runners).
    /// The limit keeps an exploration whose bounds blow up from running
    /// on; it says nothing about the space, which is covered or not.
    pub fn time_limit(&self) -> Duration {
        let scale = std::env::var("LONGSHORE_EXPLORE_TIME_SCALE")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|n| *n >= 1)
            .unwrap_or(1);
        self.timeout * scale
    }

    /// The most states generated before the exploration fails.
    pub fn states_max(&self) -> usize {
        self.states
    }

    /// The threads it explores on.
    pub fn thread_count(&self) -> usize {
        self.threads
    }

    /// The runs that audit each first merge.
    pub fn audit_runs(&self) -> u32 {
        self.audit_runs
    }

    /// The steps of each audit run.
    pub fn audit_steps(&self) -> u32 {
        self.audit_steps
    }

    /// Whether it samples random runs instead of visiting every state.
    pub fn is_sampling(&self) -> bool {
        self.sampling
    }
}
