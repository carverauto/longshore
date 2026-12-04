// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A history's default, and a machine over a generic context
//! (contract S0, S1).

use super::lamp_chart::{Ev, Lamp, Light, Sig, State, GRAPH};

#[test]
fn a_history_with_nothing_remembered_takes_its_default() {
    let mut cx: Lamp<Vec<&'static str>> = Lamp::default();
    let mut m = Light::start(&mut cx);
    assert_eq!(m.leaf(), State::off);
    assert!(cx.log.is_empty());
    // Never entered: the history's default, not the initial transition.
    assert!(m.dispatch(&mut cx, &Ev(Sig::Switch)).is_some());
    assert_eq!(cx.log, ["lit", "full"]);
    assert_eq!(m.leaf(), State::bright);
}

#[test]
fn a_history_remembers_across_an_exit() {
    let mut cx: Lamp<Vec<&'static str>> = Lamp::default();
    let mut m = Light::start(&mut cx);
    for sig in [Sig::Switch, Sig::Turn, Sig::Switch] {
        assert!(m.dispatch(&mut cx, &Ev(sig)).is_some());
    }
    assert_eq!(m.leaf(), State::off);
    cx.log.clear();
    assert!(m.dispatch(&mut cx, &Ev(Sig::Switch)).is_some());
    assert_eq!(cx.log, ["lit", "dimmed"]);
    assert_eq!(m.leaf(), State::dim);
    // A signal `off` does not name.
    assert!(m.dispatch(&mut cx, &Ev(Sig::Switch)).is_some());
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::Turn)), None);
}

#[test]
fn a_row_of_two_signals_is_one_row_taken_by_either() {
    let mut cx: Lamp<Vec<&'static str>> = Lamp::default();
    let mut m = Light::start(&mut cx);
    assert!(m.dispatch(&mut cx, &Ev(Sig::Switch)).is_some());
    assert_eq!(m.leaf(), State::bright);
    let by_tap = m.dispatch(&mut cx, &Ev(Sig::Tap));
    assert_eq!(m.leaf(), State::dim);
    assert_eq!(by_tap, Some(GRAPH.find("bright", "Tap", &[])));
    assert_eq!(by_tap, Some(GRAPH.find("bright", "Turn", &[])));
    let label = GRAPH.label(GRAPH.find("bright", "Tap", &[])).to_string();
    assert_eq!(label, "bright.Turn");
    // `dim` names `Turn` alone.
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::Tap)), None);
}
