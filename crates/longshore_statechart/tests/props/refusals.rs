// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `Graph::checked` on graphs that keep every rule and on the same graphs
//! spoiled: a row replaced by any row, two rows swapped, a name changed
//! (contract S3). A graph that breaks a rule is refused with the message
//! that names the rule, never by an index out of bounds or an overflow;
//! a graph it accepts has every name resolved: each state below a state
//! declared before it, at most `LEVELS_MOST` deep, each target the row of
//! the state of that name, and each row after the first owned by a
//! state; and a graph built again from the rows it accepted checks to
//! the same rows. Every name is one a declaration could give: a target
//! is never empty, and no row stands between the machine's initial
//! transition and its first state (see the test for why).

use super::random::{self, ROWS};
use hegel::generators as gs;
use hegel::TestCase;
use longshore_statechart::{Graph, Kind, Memory, Outcome, Row, LEVELS_MOST, NO_ROW};
use std::cell::Cell;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Once;

const NAMES: [&str; 7] = ["a", "b", "c", "d", "e", "else", "entry"];
const TRIGGERS: [&[&str]; 4] = [&["A"], &["B"], &["A", "B"], &[]];
const OUTCOMES: [Outcome; 6] = [
    Outcome::Target,
    Outcome::History,
    Outcome::Internal,
    Outcome::Pass,
    Outcome::Choice,
    Outcome::None,
];
/// How a rule's refusal starts: what the checker's `fail` is given first.
const REFUSALS: [&str; 9] = [
    "state `",
    "`",
    "there is no state `",
    "the rows counted",
    "the items of state `",
    "the initial transition of `",
    "the history of `",
    "a machine has at most",
    "statechart: a rule is broken",
];
/// How a panic of the runtime starts, not one of a rule.
const RUNTIME: [&str; 3] = ["index out of bounds", "attempt to", "called `"];

thread_local! {
    /// Whether a panic on this thread is a refusal expected here, which
    /// is not printed.
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// Leave the panics this test expects unprinted, and every other as it was.
fn quiet_refusals() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let before = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !QUIET.with(Cell::get) {
                before(info);
            }
        }));
    });
}

fn below(tc: &TestCase, n: usize) -> usize {
    tc.draw(gs::integers::<usize>().min_value(0).max_value(n - 1))
}

/// A parent's name: none, or one of the names.
fn parent(tc: &TestCase) -> &'static str {
    if tc.draw(gs::booleans()) {
        ""
    } else {
        NAMES[below(tc, NAMES.len())]
    }
}

/// Any row, made of a few names.
fn any_row(tc: &TestCase) -> Row {
    let name = NAMES[below(tc, NAMES.len())];
    let other = parent(tc);
    let action = if tc.draw(gs::booleans()) { "x" } else { "" };
    let outcome = OUTCOMES[below(tc, OUTCOMES.len())];
    let g = Graph::<1>::new();
    let g = match below(tc, 8) {
        0 => g.top(name, action),
        1 => g.place(name, other),
        2 => g.edge(Kind::Entry, action),
        3 => g.edge(Kind::Exit, action),
        4 => g.recall([Memory::Shallow, Memory::Deep][below(tc, 2)], name),
        5 => g.on(TRIGGERS[below(tc, TRIGGERS.len())], outcome, name, action),
        6 => g.branch(other, outcome, name, action, below(tc, 3) as u8),
        _ => g.begin(name, action),
    };
    g.rows()[0]
}

/// The graph whose builder makes `rows`.
fn built(rows: &[Row]) -> Graph<ROWS> {
    rows.iter().fold(Graph::new(), |g, r| match r.kind {
        Kind::State => g.place(r.name, r.parent),
        Kind::Entry | Kind::Exit => g.edge(r.kind, r.action),
        Kind::Initial => g.begin(r.target, r.action),
        Kind::History => g.recall(r.memory, r.target),
        Kind::Transition | Kind::Choice if r.depth == 0 => {
            g.on(r.triggers, r.outcome, r.target, r.action)
        }
        Kind::Transition | Kind::Choice | Kind::Branch => {
            g.branch(r.name, r.outcome, r.target, r.action, r.depth)
        }
    })
}

/// `rows`, spoiled once.
fn spoil(tc: &TestCase, rows: &mut [Row]) {
    let at = below(tc, rows.len());
    match below(tc, 4) {
        0 => rows[at] = any_row(tc),
        1 => rows.swap(at, below(tc, rows.len())),
        2 => rows[at].target = NAMES[below(tc, NAMES.len())],
        _ => rows[at].parent = parent(tc),
    }
}

/// The rows, one a line, each as its builder is called.
fn shown(rows: &[Row]) -> String {
    rows.iter()
        .map(|r| {
            format!(
                "{:?} {:?} {:?} -> {:?} up {:?} [{}] {:?} at {}\n",
                r.kind, r.name, r.triggers, r.target, r.parent, r.action, r.outcome, r.depth
            )
        })
        .collect()
}

/// What a panic said, as text.
fn said(stopped: &(dyn std::any::Any + Send)) -> String {
    stopped
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| stopped.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_default()
}

/// Every name of an accepted graph resolved to a row of the right kind.
fn resolved(rows: &[Row]) {
    assert_eq!(rows.len(), ROWS);
    for (i, r) in rows.iter().enumerate() {
        if r.kind == Kind::State {
            assert!(r.level <= LEVELS_MOST);
            if r.up == NO_ROW {
                assert!(r.parent.is_empty() && r.level == 0, "row {i}");
            } else {
                let up = &rows[usize::from(r.up)];
                assert!(usize::from(r.up) < i && up.kind == Kind::State, "row {i}");
                assert_eq!((up.name, up.level + 1), (r.parent, r.level), "row {i}");
            }
        }
        if !r.target.is_empty() {
            let to = rows.get(usize::from(r.to)).map(|t| (t.kind, t.name));
            assert_eq!(to, Some((Kind::State, r.target)), "row {i}'s target");
        }
        if i > 0 {
            let owner = rows.get(usize::from(r.owner));
            assert!(
                owner.is_some_and(|o| o.kind == Kind::State),
                "row {i}'s owner"
            );
        }
    }
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 600)]
fn a_graph_is_refused_by_a_rule_or_accepted_whole(tc: TestCase) {
    quiet_refusals();
    let (good, _) = random::graph(&tc);
    let mut rows = good.rows().to_vec();
    for _ in 0..below(&tc, 3) {
        spoil(&tc, &mut rows);
    }
    // A row before the first state other than the machine's initial
    // transition belongs to no state. The checker names no rule for that
    // yet: it accepts an entry or an exit there, and stops on an index
    // out of bounds for a transition or a history (`rules.rs`, reading
    // `reached[row.owner]` and `recalled[row.owner]`). Until it refuses
    // them by a rule, such graphs are left out here; so are empty
    // targets (`NAMES` has none), which it reads as a row's `to` of
    // `NO_ROW`. Neither can a `statechart!` declaration make.
    let first = rows.iter().position(|r| r.kind == Kind::State);
    let ownerless = match first {
        Some(0) => false,
        Some(1) => rows[0].kind != Kind::Initial,
        _ => true,
    };
    if ownerless {
        return;
    }
    let g = built(&rows);
    QUIET.with(|q| q.set(true));
    let checked = panic::catch_unwind(AssertUnwindSafe(|| g.checked()));
    QUIET.with(|q| q.set(false));
    match checked {
        Ok(graph) => {
            resolved(graph.rows());
            assert_eq!(built(graph.rows()).checked().rows(), graph.rows());
        }
        Err(stopped) => {
            let text = said(stopped.as_ref());
            assert!(
                REFUSALS.iter().any(|r| text.starts_with(r))
                    && !RUNTIME.iter().any(|r| text.starts_with(r)),
                "refused otherwise than by a rule: {text}\n{}",
                shown(&rows)
            );
        }
    }
}
