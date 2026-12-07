// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Counts (contract S4): what was never taken, and the sum of two runs.

use super::chart::GRAPH;
use longshore_statechart::{Counts, Kind, Unhandled};

#[test]
fn what_was_never_taken_names_only_rows_that_have_a_counter() {
    let rows = GRAPH.rows();
    let nothing = Counts::new(vec![0; rows.len()], Vec::new());
    let never = nothing.never(&GRAPH);
    let counted = rows.iter().filter(|r| r.counted()).count();
    assert_eq!(never.len(), counted);
    // Neither an entry, an exit nor a choice's head.
    let head = GRAPH.find("s11", "F", &[]);
    assert!(!never.contains(&head));
    for tran in &never {
        let kind = rows[tran.row() as usize].kind;
        assert!(!matches!(kind, Kind::Entry | Kind::Exit | Kind::Choice));
    }
    // Counts of fewer rows than the graph: the rest were not taken.
    let short = Counts::new(vec![1; 2], Vec::new());
    assert_eq!(short.never(&GRAPH).len(), counted - 2);
}

#[test]
fn two_runs_add_up_row_by_row_and_pair_by_pair_in_their_order() {
    let pair = |at: (usize, usize), count| Unhandled::new("leaf", "SIG", at, count);
    // Given out of their order, they are put in it.
    let mut all = Counts::new(vec![1, 0, 2], vec![pair((2, 1), 5), pair((0, 3), 1)]);
    assert_eq!(all.unhandled, [pair((0, 3), 1), pair((2, 1), 5)]);
    let more = Counts::new(vec![0, 4, 1, 7], vec![pair((2, 1), 2), pair((1, 0), 3)]);
    all.add(&more);
    assert_eq!(all.rows, [1, 4, 3, 7]);
    let summed = [pair((0, 3), 1), pair((1, 0), 3), pair((2, 1), 7)];
    assert_eq!(all.unhandled, summed);
}
