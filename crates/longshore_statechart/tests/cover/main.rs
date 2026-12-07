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
use longshore_statechart::{Coverage, Kind, Signal, Unhandled, COVER_ON};
use std::path::{Path, PathBuf};

/// How often the row of `state` for `signal` along `guards` was taken.
fn taken(state: &str, signal: &str, guards: &[&str]) -> u64 {
    COVER.count(GRAPH.find(state, signal, guards))
}

fn main() {
    const { assert!(COVER_ON, "the run counts") };
    counters();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("chart_cover");
    // What an earlier run wrote is no proof of this one.
    if dir.exists() {
        assert!(std::fs::remove_dir_all(&dir).is_ok());
    }
    models(&dir);
    a_named_row_not_taken(&dir);
    models_by_name(&dir);
    println!("chart_cover: ok");
}

/// What the machine counts, read counter by counter.
fn counters() {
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
    // A choice: the branch that ended the event is counted, and not the
    // others; the choice's head and the branch above it have no counter.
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
}

/// Two models run one after another: each one's counts are its own, and
/// the union is their sum, written as the drawing with counts.
fn models(dir: &Path) {
    let chosen = GRAPH.find("s11", "F", &["holds", "else"]);
    let mut run = Coverage::new("every", &GRAPH, &COVER, dir);
    // What was counted before the run is not the first model's.
    COVER.hit(GRAPH.state("t").row());
    let choices = run.model("choices", &[chosen, GRAPH.state("s12")], || {
        let mut cx = Core::default();
        let mut m = Every::start(&mut cx);
        assert!(m.dispatch(&mut cx, &Ev(Sig::F, true)).is_some());
    });
    let choices = choices.unwrap_or_default();
    assert_eq!(choices.taken(chosen), 1);
    assert_eq!(choices.taken(GRAPH.state("t")), 0);
    assert_eq!(choices.unhandled, []);
    // And what a model counted is cleared when it has been read.
    assert_eq!(COVER.count(chosen), 0);
    let stray = run.model("stray", &[], || {
        let mut cx = Core::default();
        let mut m = Every::start(&mut cx);
        assert!(m.dispatch(&mut cx, &Ev(Sig::J, true)).is_none());
        assert!(m.dispatch(&mut cx, &Ev(Sig::J, true)).is_none());
    });
    // The first model's counts were cleared before the second ran.
    let stray = stray.unwrap_or_default();
    assert_eq!(stray.taken(chosen), 0);
    let pair = Unhandled::new("s11", "J", (State::s11 as usize, Sig::J.index()), 2);
    assert_eq!(stray.unhandled, [pair]);
    let all = match run.finish() {
        Ok(all) => all,
        Err(said) => {
            println!("{said}");
            std::process::exit(1);
        }
    };
    assert_eq!(all.taken(GRAPH.initial("")), 2);
    assert_eq!(all.taken(chosen), 1);
    assert_eq!(all.unhandled, [pair]);
    // What neither took: the state `t` among it, and not `s11`.
    let never = all.never(&GRAPH);
    assert!(never.contains(&GRAPH.state("t")));
    assert!(!never.contains(&GRAPH.state("s11")));
    for (name, has) in [
        ("every.choices.cover.txt", "│ │ s12 ═"),
        ("every.stray.cover.txt", "unhandled  s11  J  2\n"),
        ("every.cover.txt", "unhandled  s11  J  2\n"),
    ] {
        let text = std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        assert!(text.contains(has), "{name}:\n{text}");
        assert!(text.contains(" 0 !\n"), "{name}:\n{text}");
    }
}

/// A run fails when a model did not take a row the run names for it.
fn a_named_row_not_taken(dir: &Path) {
    let mut run = Coverage::new("every_gap", &GRAPH, &COVER, dir);
    // A choice's head has no counter: naming it fails the run too.
    let head = GRAPH.find("s11", "F", &[]);
    let named = [GRAPH.state("s"), GRAPH.find("t", "I", &[]), head];
    let counts = run.model("start", &named, || {
        let mut cx = Core::default();
        let m = Every::start(&mut cx);
        assert_eq!(m.leaf(), State::s11);
    });
    assert_eq!(counts.map(|c| c.taken(GRAPH.state("s"))), Some(1));
    assert_eq!(
        run.finish(),
        Err(String::from(
            "start: `t.I` was not taken\nstart: `s11.F` has no counter\n"
        ))
    );
}

/// A run handed model names runs those models only, and passes over
/// what a test harness would be handed.
fn models_by_name(dir: &Path) {
    let args = ["--test-threads", "4", "second", "--nocapture"].map(String::from);
    let mut run = Coverage::new("every_named", &GRAPH, &COVER, dir).only(args);
    let mut ran = Vec::new();
    for model in ["first", "second", "4"] {
        if run.model(model, &[], || ran.push(model)).is_some() {
            assert_eq!(model, "second");
        }
    }
    assert_eq!(ran, ["second"]);
    assert!(run.finish().is_ok());
    // A run asked for a model it has not got ran nothing, and fails.
    let none = Coverage::new("every_none", &GRAPH, &COVER, dir).only([String::from("third")]);
    assert_eq!(none.finish(), Err(String::from("no model ran\n")));
}
