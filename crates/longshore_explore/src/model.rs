// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The stateright model of a scenario: a state is where a list of answers
//! leads, an action answers the decision asked next, and the properties are
//! read from what the scenario saw.

use super::audit::Audit;
use super::replay::{replay, State};
use super::scenario::{Scenario, MOST};
use stateright::{Model, Property};

/// The properties every exploration has, beside its scenario's own.
pub const FINISHED: &str = "finishes within its bound on steps";
/// A run never comes back to a state it passed.
pub const NO_CYCLE: &str = "never comes back to a state it passed";
/// A run ends with nothing pending and every call answered.
pub const SETTLED: &str = "ends with nothing pending and every call answered";

/// A scenario explored.
pub struct Explorer<S: Scenario> {
    scenario: S,
    audit: Audit,
}

impl<S: Scenario> Explorer<S> {
    pub fn new(scenario: S) -> Explorer<S> {
        Explorer {
            scenario,
            audit: Audit::new(),
        }
    }

    pub fn audit(&self) -> &Audit {
        &self.audit
    }

    fn visit(&self, path: &[u16]) -> State {
        let state = replay(&self.scenario, path);
        self.audit
            .merged(&self.scenario, state.quiet(), &state.path()[..state.at()]);
        state
    }
}

fn holds<S: Scenario, const I: usize>(_: &Explorer<S>, s: &State) -> bool {
    s.seen().broken_bits() & (1 << I) == 0
}

fn reached<S: Scenario, const I: usize>(_: &Explorer<S>, s: &State) -> bool {
    s.seen().reached_bits() & (1 << I) != 0
}

type Condition<S> = fn(&Explorer<S>, &State) -> bool;

macro_rules! table {
    ($f:ident, $s:ty) => {
        [
            $f::<$s, 0>,
            $f::<$s, 1>,
            $f::<$s, 2>,
            $f::<$s, 3>,
            $f::<$s, 4>,
            $f::<$s, 5>,
            $f::<$s, 6>,
            $f::<$s, 7>,
            $f::<$s, 8>,
            $f::<$s, 9>,
            $f::<$s, 10>,
            $f::<$s, 11>,
            $f::<$s, 12>,
            $f::<$s, 13>,
            $f::<$s, 14>,
            $f::<$s, 15>,
        ]
    };
}

impl<S: Scenario> Model for Explorer<S> {
    type State = State;
    type Action = u16;

    fn init_states(&self) -> Vec<State> {
        vec![self.visit(&[])]
    }

    fn actions(&self, state: &State, actions: &mut Vec<u16>) {
        if let Some(next) = state.next() {
            actions.extend(0..next.answers());
        }
    }

    fn next_state(&self, state: &State, answer: u16) -> Option<State> {
        let mut path = Vec::with_capacity(state.path().len() + 1);
        path.extend_from_slice(state.path());
        path.push(answer);
        Some(self.visit(&path))
    }

    fn properties(&self) -> Vec<Property<Self>> {
        let invariants = self.scenario.invariants();
        let cases = self.scenario.cases();
        assert!(invariants.len() <= MOST && cases.len() <= MOST);
        let holds: [Condition<S>; MOST] = table!(holds, S);
        let reached: [Condition<S>; MOST] = table!(reached, S);
        let mut properties = vec![
            Property::always(FINISHED, |_, s: &State| !s.seen().is_cut()),
            Property::always(NO_CYCLE, |_, s: &State| !s.seen().is_cycle()),
            // Judged only of runs that ended on their own: one stopped by a
            // broken invariant, a cycle or its bound fails as that.
            Property::always(SETTLED, |_, s: &State| {
                let seen = s.seen();
                s.next().is_some()
                    || seen.is_cut()
                    || seen.is_cycle()
                    || seen.broken_bits() != 0
                    || seen.is_settled()
            }),
        ];
        for (name, f) in invariants.iter().zip(holds) {
            properties.push(Property::always(name, f));
        }
        for (name, f) in cases.iter().zip(reached) {
            properties.push(Property::sometimes(name, f));
        }
        properties
    }
}
