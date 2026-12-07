// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A state may hold as many transitions, choices and branches as a
//! machine has rows (contract S3): its items are counted in a number that
//! cannot overflow below 65,535 rows.

use longshore_statechart::{Graph, Kind, Outcome};

/// The levels of choices below the signal of the one state.
const LEVELS: u8 = 7;

/// The rows of a choice whose branches `[ok]` and `[no]` are choices
/// again for `levels` levels, each ending in `[else]`.
const fn tree_rows(levels: u8) -> usize {
    if levels == 1 {
        3
    } else {
        3 + 2 * tree_rows(levels - 1)
    }
}

/// The machine's initial transition, the state, and its signal's choice.
const ROWS: usize = 3 + tree_rows(LEVELS);

/// The branches of a choice at `depth`, with `levels` below it.
const fn tree<const N: usize>(mut g: Graph<N>, depth: u8, levels: u8) -> Graph<N> {
    let guards = ["ok", "no"];
    let mut i = 0;
    while i < guards.len() {
        if levels > 1 {
            g = g.branch(guards[i], Outcome::Choice, "", "", depth);
            g = tree(g, depth + 1, levels - 1);
        } else {
            g = g.branch(guards[i], Outcome::Target, "a", "", depth);
        }
        i += 1;
    }
    g.branch("else", Outcome::Internal, "", "", depth)
}

/// One state with a choice of hundreds of rows on one signal.
static WIDE: Graph<ROWS> = tree(
    Graph::new()
        .top("a", "")
        .place("a", "")
        .on(&["A"], Outcome::Choice, "", ""),
    1,
    LEVELS,
)
.checked();

#[test]
fn a_state_with_more_than_255_rows_of_transitions_compiles() {
    let rows = WIDE.rows();
    assert_eq!(rows.len(), ROWS);
    let items = rows
        .iter()
        .filter(|r| matches!(r.kind, Kind::Transition | Kind::Choice | Kind::Branch))
        .count();
    assert!(items >= 300, "{items} rows of transitions in state `a`");
}
