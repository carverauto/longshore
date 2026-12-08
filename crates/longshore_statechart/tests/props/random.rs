// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Graphs made at random, each one the notation's rules accept (`checked`
//! is run on it): for the interpreter (`walks`), the drawing (`drawn`)
//! and the checker (`refusals`). Now and then a tall one, down to the
//! deepest a state may lie; rows of one signal and of two; choices one in
//! another, a guard's and an `[else]`'s outcome leaving the event to the
//! parent; transitions into the history of any state that declares one,
//! from above it and from below.

use hegel::generators as gs;
use hegel::TestCase;
use longshore_statechart::{Graph, Kind, Memory, Outcome, LEVELS_MOST};

/// The rows of a graph made here: exactly.
pub(super) const ROWS: usize = 64;
/// The most states of one.
const STATES_MOST: usize = 16;
/// The most states of one that is not tall, and how deep a state of it
/// lies at most.
const STATES_SHORT: usize = 8;
const LEVELS_SHORT: usize = 3;
static SIGNALS: [&str; 5] = ["A", "B", "C", "D", "E"];
const GUARDS: [&str; 3] = ["g0", "g1", "g2"];
const ACTIONS: [&str; 3] = ["x0", "x1", "x2"];
pub(super) const NAMES: [&str; STATES_MOST] = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p",
];

pub(super) fn below(tc: &TestCase, n: usize) -> usize {
    tc.draw(gs::integers::<usize>().min_value(0).max_value(n - 1))
}

pub(super) fn coin(tc: &TestCase) -> bool {
    tc.draw(gs::booleans())
}

/// An action's name, or none.
fn action(tc: &TestCase) -> &'static str {
    if coin(tc) {
        ACTIONS[below(tc, ACTIONS.len())]
    } else {
        ""
    }
}

/// A name that lives as long as the graph's rows must.
fn leaked(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

/// The states of a graph to be: each one's parent, in an order that is
/// depth first, and what follows from it.
struct Tree {
    parent: Vec<Option<usize>>,
}

impl Tree {
    /// Mostly up to eight states, four levels. One time in eight a tall
    /// one, twelve to sixteen states, each one level deeper than the last
    /// three times in four; half of those a chain of sixteen, the deepest
    /// the notation allows.
    fn random(tc: &TestCase) -> Tree {
        let tall = below(tc, 8) == 0;
        let chain = tall && coin(tc);
        let (count, deepest) = match (tall, chain) {
            (_, true) => (STATES_MOST, usize::from(LEVELS_MOST)),
            (true, false) => (STATES_MOST - below(tc, 5), usize::from(LEVELS_MOST)),
            (false, _) => (1 + below(tc, STATES_SHORT), LEVELS_SHORT),
        };
        let mut parent = Vec::new();
        let mut path: Vec<usize> = Vec::new();
        for state in 0..count {
            // Under one of the states on the way to the last, or on top.
            let room = path.len().min(deepest);
            let depth = if chain || (tall && below(tc, 4) != 0) {
                room
            } else {
                below(tc, room + 1)
            };
            path.truncate(depth);
            parent.push(path.last().copied());
            path.push(state);
        }
        Tree { parent }
    }

    fn is_below(&self, state: usize, above: usize) -> bool {
        let mut at = self.parent[state];
        while let Some(up) = at {
            if up == above {
                return true;
            }
            at = self.parent[up];
        }
        false
    }

    fn descendants(&self, above: usize) -> Vec<usize> {
        (0..self.parent.len())
            .filter(|&s| self.is_below(s, above))
            .collect()
    }

    fn children(&self, above: usize) -> Vec<usize> {
        (0..self.parent.len())
            .filter(|&s| self.parent[s] == Some(above))
            .collect()
    }
}

/// A graph being made, with the rows it has and may still take.
struct Making {
    graph: Graph<ROWS>,
    used: usize,
    /// The rows the states still to come cannot do without.
    owed: usize,
    /// For each state, the history it declares: its kind and default.
    histories: Vec<Option<(Memory, usize)>>,
}

impl Making {
    /// Whether `more` rows may be taken beyond what is owed.
    fn room(&self, more: usize) -> bool {
        self.used + self.owed + more <= ROWS
    }

    /// An outcome that leads somewhere or nowhere, never to the parent:
    /// its kind, and its target, into the history of any state that has
    /// one, declared before the source or after it.
    fn outcome(&self, tc: &TestCase, states: usize) -> (Outcome, &'static str) {
        let recalled: Vec<usize> = (0..states)
            .filter(|&s| self.histories[s].is_some())
            .collect();
        match below(tc, 4) {
            0 if !recalled.is_empty() => {
                let to = recalled[below(tc, recalled.len())];
                (Outcome::History, NAMES[to])
            }
            1 => (Outcome::Internal, ""),
            _ => (Outcome::Target, NAMES[below(tc, states)]),
        }
    }

    /// A choice's branches at nesting `depth`: guards that differ, then
    /// `[else]`. A branch may leave the event to the parent where no
    /// action came before on its way, a guard's at any time and an
    /// `[else]`'s once some outcome of the signal does not, so that not
    /// every outcome does; `handled` says whether one does not yet.
    fn branches(
        &mut self,
        tc: &TestCase,
        states: usize,
        (depth, acted): (u8, bool),
        handled: &mut bool,
    ) {
        let guarded = 1 + below(tc, 2);
        for &guard in GUARDS.iter().take(guarded) {
            if depth == 1 && self.room(4) && below(tc, 4) == 0 {
                let before = action(tc);
                self.graph = self.graph.branch(guard, Outcome::Choice, "", before, depth);
                self.used += 1;
                let on = (depth + 1, acted || !before.is_empty());
                self.branches(tc, states, on, handled);
            } else if !acted && below(tc, 4) == 0 {
                self.graph = self.graph.branch(guard, Outcome::Pass, "", "", depth);
                self.used += 1;
            } else {
                let (outcome, target) = self.outcome(tc, states);
                self.graph = self.graph.branch(guard, outcome, target, action(tc), depth);
                self.used += 1;
                *handled = true;
            }
        }
        if !acted && *handled && below(tc, 4) == 0 {
            self.graph = self.graph.branch("else", Outcome::Pass, "", "", depth);
        } else {
            let (outcome, target) = self.outcome(tc, states);
            self.graph = self
                .graph
                .branch("else", outcome, target, action(tc), depth);
            *handled = true;
        }
        self.used += 1;
    }

    /// The transitions of a state on some of the signals, a row now and
    /// then on two of them.
    fn transitions(&mut self, tc: &TestCase, states: usize) {
        let mut at = 0;
        while at < SIGNALS.len() {
            let take = if at + 1 < SIGNALS.len() && below(tc, 4) == 0 {
                2
            } else {
                1
            };
            let triggers: &'static [&'static str] = &SIGNALS[at..at + take];
            at += take;
            if below(tc, 3) != 0 {
                continue;
            }
            if self.room(8) && below(tc, 3) == 0 {
                let before = action(tc);
                self.graph = self.graph.on(triggers, Outcome::Choice, "", before);
                self.used += 1;
                self.branches(tc, states, (1, !before.is_empty()), &mut false);
            } else if self.room(1) {
                let (outcome, target) = self.outcome(tc, states);
                self.graph = self.graph.on(triggers, outcome, target, action(tc));
                self.used += 1;
            }
        }
    }
}

/// For each state with substates, half the time a history: shallow, its
/// default a direct substate, or deep, any state below it.
fn histories(tc: &TestCase, tree: &Tree) -> Vec<Option<(Memory, usize)>> {
    (0..tree.parent.len())
        .map(|s| {
            let (children, below_s) = (tree.children(s), tree.descendants(s));
            if children.is_empty() || !coin(tc) {
                None
            } else if coin(tc) {
                Some((Memory::Shallow, children[below(tc, children.len())]))
            } else {
                Some((Memory::Deep, below_s[below(tc, below_s.len())]))
            }
        })
        .collect()
}

/// A graph of `ROWS` rows that keeps every rule, and how many states it
/// has.
pub(super) fn graph(tc: &TestCase) -> (Graph<ROWS>, usize) {
    let tree = Tree::random(tc);
    let states = tree.parent.len();
    let first = below(tc, states);
    let recall = histories(tc, &tree);
    // A state's own row, an initial transition if it has substates, its
    // history if it has one, and in the first state a transition to every
    // other, so that each is reached: at most 62 rows with 16 states.
    let needs = |s: usize| {
        1 + usize::from(!tree.children(s).is_empty())
            + usize::from(recall[s].is_some())
            + if s == first { states - 1 } else { 0 }
    };
    let mut making = Making {
        graph: Graph::new().top(NAMES[first], action(tc)),
        used: 1,
        owed: (0..states).map(needs).sum(),
        histories: recall.clone(),
    };
    for s in 0..states {
        let (children, below_s) = (tree.children(s), tree.descendants(s));
        making.owed -= needs(s);
        making.graph = making
            .graph
            .place(NAMES[s], tree.parent[s].map_or("", |p| NAMES[p]));
        making.used += 1;
        for kind in [Kind::Entry, Kind::Exit] {
            if making.room(needs(s)) && coin(tc) {
                making.graph = making.graph.edge(kind, ACTIONS[below(tc, ACTIONS.len())]);
                making.used += 1;
            }
        }
        if !children.is_empty() {
            let to = below_s[below(tc, below_s.len())];
            making.graph = making.graph.begin(NAMES[to], action(tc));
            making.used += 1;
        }
        if let Some((memory, default)) = making.histories[s] {
            making.graph = making.graph.recall(memory, NAMES[default]);
            making.used += 1;
        }
        if s == first {
            for other in (0..states).filter(|&o| o != first) {
                let reach: &'static [&'static str] = Vec::leak(vec![leaked(format!("R{other}"))]);
                making.graph = making.graph.on(reach, Outcome::Target, NAMES[other], "");
                making.used += 1;
            }
        }
        making.transitions(tc, states);
    }
    // The last state takes what rows are left: signals it does nothing on.
    for pad in making.used..ROWS {
        let unused: &'static [&'static str] = Vec::leak(vec![leaked(format!("P{pad}"))]);
        making.graph = making.graph.on(unused, Outcome::Internal, "", "");
    }
    (making.graph.checked(), states)
}
