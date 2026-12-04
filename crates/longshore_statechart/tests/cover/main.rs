// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A coverage run (contract S4): one process, one machine's counters. What
//! a run took is counted row by row; what it did not take stays at zero;
//! a signal no state handled is counted against the leaf it arrived in.

#[path = "../charts/every.rs"]
mod chart;

use chart::{Core, Ev, Every, Sig, State, COVER, GRAPH, ROWS};
use longshore_statechart::{Kind, Signal, COVER_ON};

/// How often the row of `state` for `signal` along `guards` was taken.
fn taken(state: &str, signal: &str, guards: &[&str]) -> u32 {
    COVER.count(GRAPH.find(state, signal, guards))
}

fn main() {
    const { assert!(COVER_ON, "the run counts") };
    let mut cx = Core::default();
    let mut m = Every::start(&mut cx);
    // The machine's initial transition, the states entered, and the
    // initial transition of `s`.
    assert_eq!(COVER.count(GRAPH.initial("")), 1);
    for (state, entered) in [("s", 1), ("s1", 1), ("s11", 1), ("s12", 0), ("t", 0)] {
        assert_eq!(COVER.count(GRAPH.state(state)), entered, "{state}");
    }
    assert_eq!(COVER.count(GRAPH.initial("s")), 1);
    assert_eq!(COVER.count(GRAPH.initial("s1")), 0);
    // A choice: its head, the branch whose guard held, and the branch
    // within it that ended the event; not the others.
    assert!(m.dispatch(&mut cx, &Ev(Sig::F, true)).is_some());
    assert_eq!(taken("s11", "F", &["holds", "else"]), 1);
    assert_eq!(taken("s11", "F", &["never"]), 0);
    assert_eq!(taken("s11", "F", &["else"]), 0);
    assert_eq!(COVER.count(GRAPH.state("s12")), 1);
    // A signal no state handles, in `s12`.
    assert!(m.dispatch(&mut cx, &Ev(Sig::J, true)).is_none());
    assert_eq!(m.leaf(), State::s12);
    assert_eq!(
        COVER.missed(State::s12 as u8, Sig::J.index(), Sig::COUNT),
        1
    );
    assert_eq!(
        COVER.missed(State::s11 as u8, Sig::J.index(), Sig::COUNT),
        0
    );
    // What the run did not reach is there to be listed.
    let rows = GRAPH.rows();
    let unreached = (0..ROWS)
        .filter(|&i| rows[i].kind == Kind::State)
        .map(|i| rows[i].name)
        .filter(|name| COVER.count(GRAPH.state(name)) == 0)
        .collect::<Vec<_>>();
    assert_eq!(unreached, ["s2", "s21", "t"]);
    COVER.reset();
    assert_eq!(COVER.count(GRAPH.initial("")), 0);
    println!("chart_cover: ok");
}
