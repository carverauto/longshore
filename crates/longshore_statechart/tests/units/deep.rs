// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The notation's limits, kept and run: fifteen levels below a top
//! state, and fifteen choices one in another (contract S2, S3).

use super::deep_chart::{Deep, Depth, Ev, Sig, State, GRAPH};
use longshore_statechart::Graph;

#[test]
fn sixteen_states_one_in_another_are_entered_and_left_whole() {
    let mut cx = Depth::default();
    let mut m = Deep::start(&mut cx);
    assert_eq!((m.leaf(), cx.active, cx.entered), (State::l15, 16, 16));
    // To the outermost, fifteen levels above: the fifteen below it are
    // left, and entered again by their initial transitions.
    assert!(m.dispatch(&mut cx, &Ev(Sig::A)).is_some());
    assert_eq!((m.leaf(), cx.active, cx.entered), (State::l15, 16, 31));
    // Out of all sixteen, and back through a deep history to the leaf.
    assert_eq!(
        m.dispatch(&mut cx, &Ev(Sig::C)),
        Some(GRAPH.find("l00", "C", &[]))
    );
    assert_eq!((m.leaf(), cx.active), (State::out, 0));
    assert_eq!(
        m.dispatch(&mut cx, &Ev(Sig::C)),
        Some(GRAPH.find("out", "C", &[]))
    );
    assert_eq!((m.leaf(), cx.active, cx.entered), (State::l15, 16, 47));
    // Out again, and straight to the deepest state: the sixteen states on
    // the way are entered by one transition, none left out.
    assert!(m.dispatch(&mut cx, &Ev(Sig::C)).is_some());
    assert_eq!((m.leaf(), cx.active), (State::out, 0));
    assert_eq!(
        m.dispatch(&mut cx, &Ev(Sig::D)),
        Some(GRAPH.find("out", "D", &[]))
    );
    assert_eq!((m.leaf(), cx.active, cx.entered), (State::l15, 16, 63));
}

#[test]
fn a_branch_fifteen_choices_deep_is_taken_and_labelled_by_its_whole_path() {
    let mut cx = Depth::default();
    let mut m = Deep::start(&mut cx);
    let innermost = GRAPH.find("l15", "B", &["ok"; 15]);
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::B)), Some(innermost));
    assert_eq!(cx.counted, 1);
    let label = format!("l15.B{}", "[ok]".repeat(15));
    assert_eq!(GRAPH.label(innermost).to_string(), label);
    let beside = GRAPH.find("l15", "B", &["ok", "ok", "else"]);
    assert_eq!(GRAPH.label(beside).to_string(), "l15.B[ok][ok][else]");
}

#[test]
#[should_panic(expected = "the rows counted and the rows built differ")]
fn a_graph_of_fewer_rows_than_were_counted_is_refused() {
    let short = Graph::<3>::new().top("a", "").place("a", "").checked();
    assert_eq!(short.rows().len(), 3);
}
