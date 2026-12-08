// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The interpreter run on graphs made at random keeps S1's invariants:
//! after each event it rests in a leaf, with the states above it active
//! and no other, and a transition's target is active.

use super::interp::{Interp, World};
use super::random::{below, coin, graph};
use hegel::TestCase;
use longshore_statechart::{Kind, Outcome, Row};
use std::cell::Cell;
use std::collections::BTreeSet;

/// A context for a graph made at random: guards answer from a list drawn
/// beforehand, and every action is written down.
struct Anything {
    answers: Vec<bool>,
    asked: Cell<usize>,
    ran: Vec<String>,
}

impl World for Anything {
    type Ev = ();
    fn guard(&self, _name: &str, (): &()) -> bool {
        let at = self.asked.get();
        self.asked.set(at + 1);
        self.answers[at % self.answers.len()]
    }
    fn act(&mut self, name: &str, (): &()) {
        self.ran.push(name.to_owned());
    }
    fn edge(&mut self, name: &str) {
        self.ran.push(name.to_owned());
    }
}

/// Whether the state at row `state` has a substate.
fn has_substates(rows: &[Row], state: usize) -> bool {
    rows.iter()
        .any(|r| r.kind == Kind::State && r.up as usize == state)
}

/// The signals a walk draws from: every signal a state names, each once,
/// but of the padding signals, which only the last state names and which
/// do nothing, the first alone.
fn signals(rows: &[Row]) -> Vec<&'static str> {
    let named: BTreeSet<&'static str> = rows
        .iter()
        .filter(|r| r.depth == 0)
        .flat_map(|r| r.triggers.iter().copied())
        .collect();
    let pad = named.iter().copied().find(|s| s.starts_with('P'));
    named
        .iter()
        .copied()
        .filter(|s| !s.starts_with('P'))
        .chain(pad)
        .collect()
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 400)]
fn the_interpreter_keeps_the_contracts_invariants_on_any_graph(tc: TestCase) {
    let (made, _) = graph(&tc);
    let rows = made.rows();
    let mut world = Anything {
        answers: (0..16).map(|_| coin(&tc)).collect(),
        asked: Cell::new(0),
        ran: Vec::new(),
    };
    let mut machine = Interp::start(rows, &mut world);
    let signals = signals(rows);
    for _ in 0..below(&tc, 40) {
        let signal = signals[below(&tc, signals.len())];
        let (leaf, ran) = (machine.leaf, world.ran.len());
        let taken = machine.dispatch(&mut world, signal, &());
        // It rests in a leaf, with the states above it active and no other.
        assert!(!has_substates(rows, machine.leaf));
        assert!(machine.active_is_the_path_to_the_leaf());
        match taken.map(|t| rows[t as usize]) {
            None => assert_eq!((machine.leaf, world.ran.len()), (leaf, ran), "unhandled"),
            Some(row) => {
                assert!(matches!(row.kind, Kind::Transition | Kind::Branch));
                match row.outcome {
                    // The target is active afterwards.
                    Outcome::Target | Outcome::History => {
                        assert!(machine.active.contains(&(row.to as usize)));
                    }
                    Outcome::Internal => assert_eq!(machine.leaf, leaf),
                    Outcome::None | Outcome::Pass | Outcome::Choice => {
                        panic!("no outcome that ends an event: {row:?}")
                    }
                }
            }
        }
    }
}
