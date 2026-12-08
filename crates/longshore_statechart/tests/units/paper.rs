// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The paper's machines (the toaster oven, the PELICAN crossing and
//! `QHsmTst`): their drawings, kept as snapshots and read against the
//! paper's figures, and what they do.

use super::{pelican_chart, qhsmtst_chart, toaster_chart};
use longshore_statechart::{check_drawing, to_qmodel, View};
use std::path::PathBuf;

fn kept(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/model")
        .join(name)
}

#[test]
fn the_papers_machines_are_drawn() {
    let all = View::new();
    let toaster = toaster_chart::GRAPH.rows();
    assert_eq!(check_drawing(toaster, &all, &kept("toaster.txt")), Ok(()));
    let pelican = pelican_chart::GRAPH.rows();
    assert_eq!(check_drawing(pelican, &all, &kept("pelican.txt")), Ok(()));
    let qhsmtst = qhsmtst_chart::GRAPH.rows();
    assert_eq!(check_drawing(qhsmtst, &all, &kept("qhsmtst.txt")), Ok(()));
}

#[test]
fn the_pelican_crossing_is_drawn_as_the_papers_figure_4_folds_it() {
    // Fig. 4 has `carsEnabled` and `pedsWalk` folded: three lanes pass
    // the rail of `pedsEnabled`, and none ends on it.
    let folded = View::new().fold(&["carsEnabled", "pedsWalk"]);
    let rows = pelican_chart::GRAPH.rows();
    assert_eq!(
        check_drawing(rows, &folded, &kept("pelican.fig4.txt")),
        Ok(())
    );
}

/// What QP's `QHsm` displays for an event, as this crate orders it: QP
/// runs a transition's action in the source, before any exit, and S1
/// runs it between the exits and the entries.
fn reordered(qp: &str) -> Vec<&str> {
    let mut said: Vec<&str> = qp.split(';').filter(|s| !s.is_empty()).collect();
    let exits = said
        .iter()
        .skip(1)
        .take_while(|s| s.ends_with("-EXIT"))
        .count();
    said[..=exits].rotate_left(1);
    said
}

/// The log of QP's `qhsmtst` example, verbatim and in its order: the file
/// `posix-win32/qhsmtst/log.txt` of
/// <https://github.com/QuantumLeaps/qpc-examples> (commit `48dcbd5a`,
/// 2026-12-06), written by QP 8.1.5 for the events its `main.c`
/// dispatches. Its first line names the version, its second is what
/// starting displayed, and each line after it is an event's signal and
/// what dispatching it displayed.
const QP_LOG: &str = "QHsmTst example, QP 8.1.5
top-INIT;s-ENTRY;s2-ENTRY;s2-INIT;s21-ENTRY;s211-ENTRY;
A:s21-A;s211-EXIT;s21-EXIT;s21-ENTRY;s21-INIT;s211-ENTRY;
B:s21-B;s211-EXIT;s211-ENTRY;
D:s211-D;s211-EXIT;s21-INIT;s211-ENTRY;
E:s-E;s211-EXIT;s21-EXIT;s2-EXIT;s1-ENTRY;s11-ENTRY;
I:s1-I;
F:s1-F;s11-EXIT;s1-EXIT;s2-ENTRY;s21-ENTRY;s211-ENTRY;
I:s2-I;
I:s-I;
F:s2-F;s211-EXIT;s21-EXIT;s2-EXIT;s1-ENTRY;s11-ENTRY;
A:s1-A;s11-EXIT;s1-EXIT;s1-ENTRY;s1-INIT;s11-ENTRY;
B:s1-B;s11-EXIT;s11-ENTRY;
D:s1-D;s11-EXIT;s1-EXIT;s-INIT;s1-ENTRY;s11-ENTRY;
D:s11-D;s11-EXIT;s1-INIT;s11-ENTRY;
E:s-E;s11-EXIT;s1-EXIT;s1-ENTRY;s11-ENTRY;
G:s11-G;s11-EXIT;s1-EXIT;s2-ENTRY;s21-ENTRY;s211-ENTRY;
H:s211-H;s211-EXIT;s21-EXIT;s2-EXIT;s-INIT;s1-ENTRY;s11-ENTRY;
H:s11-H;s11-EXIT;s1-EXIT;s-INIT;s1-ENTRY;s11-ENTRY;
C:s1-C;s11-EXIT;s1-EXIT;s2-ENTRY;s2-INIT;s21-ENTRY;s211-ENTRY;
G:s21-G;s211-EXIT;s21-EXIT;s2-EXIT;s1-ENTRY;s1-INIT;s11-ENTRY;
C:s1-C;s11-EXIT;s1-EXIT;s2-ENTRY;s2-INIT;s21-ENTRY;s211-ENTRY;
C:s2-C;s211-EXIT;s21-EXIT;s2-EXIT;s1-ENTRY;s1-INIT;s11-ENTRY;";

/// A signal of `qhsmtst` by its letter in QP's log.
fn signal(letter: &str) -> qhsmtst_chart::Sig {
    use qhsmtst_chart::Sig;
    match letter {
        "A" => Sig::A,
        "B" => Sig::B,
        "C" => Sig::C,
        "D" => Sig::D,
        "E" => Sig::E,
        "F" => Sig::F,
        "G" => Sig::G,
        "H" => Sig::H,
        "I" => Sig::I,
        other => panic!("no signal `{other}` in QP's log"),
    }
}

#[test]
fn qhsmtst_displays_what_qp_displays_but_for_the_actions_place() {
    use qhsmtst_chart::{Ev, QHsmTst, Sig, State, Tst};
    let mut lines = QP_LOG.lines();
    assert_eq!(lines.next(), Some("QHsmTst example, QP 8.1.5"));
    let mut cx = Tst::default();
    let mut m = QHsmTst::start(&mut cx);
    let started = lines.next().unwrap_or_default();
    assert_eq!(cx.out, started.split_terminator(';').collect::<Vec<_>>());
    let mut events = 0;
    for (at, line) in lines.enumerate() {
        let (letter, qp) = line.split_once(':').unwrap();
        let signal = signal(letter);
        cx.out.clear();
        let taken = m.dispatch(&mut cx, &Ev(signal));
        assert!(taken.is_some(), "event {at}, {signal:?}");
        assert_eq!(cx.out, reordered(qp), "event {at}, {signal:?}");
        events += 1;
    }
    assert_eq!(events, 21);
    assert_eq!(m.leaf(), State::s11);
    // After QP's log: `D` in `s11` with `foo` clear is left to `s1`, which
    // takes it to `s` and sets `foo`; with `foo` set, `s11` takes it to
    // `s1` and clears it. `s1` meets `D` only with `foo` clear: its
    // `[else] pass` is never taken.
    assert!(!cx.foo);
    let by_s1 = Some(qhsmtst_chart::GRAPH.find("s1", "D", &["no_foo"]));
    let by_s11 = Some(qhsmtst_chart::GRAPH.find("s11", "D", &["foo"]));
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::D)), by_s1);
    assert!(cx.foo);
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::D)), by_s11);
    assert!(!cx.foo);
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::D)), by_s1);
    assert!(cx.foo);
    cx.foo = true;
    cx.out.clear();
    assert_eq!(
        m.dispatch(&mut cx, &Ev(Sig::D)),
        Some(qhsmtst_chart::GRAPH.find("s11", "D", &["foo"]))
    );
}

#[test]
fn the_toaster_heats_opens_and_closes_into_its_history() {
    use toaster_chart::{Ev, Oven, Sig, State, Toaster};
    let mut cx = Oven::default();
    let mut m = Toaster::start(&mut cx);
    assert_eq!(cx.out, ["door-Closed", "toaster-Off"]);
    let said = |toaster: &mut Toaster, oven: &mut Oven, signal: Sig| {
        oven.out.clear();
        assert!(toaster.dispatch(oven, &Ev(signal)).is_some(), "{signal:?}");
        oven.out.clone()
    };
    assert_eq!(said(&mut m, &mut cx, Sig::TOAST), ["heater-On", "toasting"]);
    assert_eq!(
        said(&mut m, &mut cx, Sig::OPEN),
        ["heater-Off", "door-Open,lamp-On"]
    );
    // Into the history of `doorClosed`: `heating`, and by its initial
    // transition to `toasting`.
    let back = [
        "lamp-Off",
        "door-Closed",
        "heater-On",
        "heating-init",
        "toasting",
    ];
    assert_eq!(said(&mut m, &mut cx, Sig::CLOSE), back);
    assert_eq!(m.leaf(), State::toasting);
    // From `doorClosed` to a state two below it: `heating` is left and
    // entered, `doorClosed` neither.
    assert_eq!(
        said(&mut m, &mut cx, Sig::BAKE),
        ["heater-Off", "heater-On", "baking"]
    );
    assert_eq!(
        said(&mut m, &mut cx, Sig::OFF),
        ["heater-Off", "toaster-Off"]
    );
    assert_eq!(said(&mut m, &mut cx, Sig::OPEN), ["door-Open,lamp-On"]);
    assert_eq!(
        said(&mut m, &mut cx, Sig::CLOSE),
        ["lamp-Off", "door-Closed", "toaster-Off"]
    );
    assert_eq!(m.leaf(), State::off);
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::CLOSE)), None);
}

#[test]
fn the_pelican_crossing_goes_round_and_comes_back_from_offline_where_it_was() {
    use pelican_chart::{Crossing, Ev, Pelican, Sig, State, GRAPH};
    let mut cx = Crossing::default();
    let mut m = Pelican::start(&mut cx);
    let start = [
        "subscribe",
        "cars RED, peds DONT_WALK",
        "cars GREEN",
        "carsGreenNoPed",
    ];
    assert_eq!(cx.out, start);
    let said = |pelican: &mut Pelican, crossing: &mut Crossing, signal: Sig| {
        crossing.out.clear();
        assert!(
            pelican.dispatch(crossing, &Ev(signal)).is_some(),
            "{signal:?}"
        );
        crossing.out.clone()
    };
    assert_eq!(
        said(&mut m, &mut cx, Sig::PEDS_WAITING),
        ["carsGreenPedWait"]
    );
    assert_eq!(
        said(&mut m, &mut cx, Sig::TIMEOUT),
        ["disarm", "cars YELLOW"]
    );
    assert_eq!(
        said(&mut m, &mut cx, Sig::TIMEOUT),
        ["disarm", "cars RED", "peds WALK"]
    );
    assert_eq!(said(&mut m, &mut cx, Sig::TIMEOUT), ["disarm", "pedsFlash"]);
    // Twice two flashes and one: the light is on for an even count.
    for shown in [
        "peds DONT_WALK",
        "peds BLANK",
        "peds DONT_WALK",
        "peds BLANK",
    ] {
        assert_eq!(said(&mut m, &mut cx, Sig::TIMEOUT), [shown]);
    }
    cx.out.clear();
    let last = m.dispatch(&mut cx, &Ev(Sig::TIMEOUT));
    assert_eq!(
        last,
        Some(GRAPH.find("pedsFlash", "TIMEOUT", &["more", "on"]))
    );
    assert_eq!((cx.flashes, m.leaf()), (0, State::pedsFlash));
    let round = ["disarm", "peds DONT_WALK", "cars GREEN", "carsGreenNoPed"];
    assert_eq!(said(&mut m, &mut cx, Sig::TIMEOUT), round);
    assert_eq!(said(&mut m, &mut cx, Sig::TIMEOUT), ["carsGreenInt"]);
    assert_eq!(
        said(&mut m, &mut cx, Sig::OFF),
        ["disarm", "cars RED", "offline"]
    );
    assert_eq!(
        said(&mut m, &mut cx, Sig::TIMEOUT),
        ["cars BLANK, peds BLANK"]
    );
    // Into the deep history of `operational`: the leaf it was in.
    let back = [
        "disarm",
        "cars RED, peds DONT_WALK",
        "cars GREEN",
        "carsGreenInt",
    ];
    assert_eq!(said(&mut m, &mut cx, Sig::ON), back);
    assert_eq!(m.leaf(), State::carsGreenInt);
}

#[test]
fn the_papers_machines_are_exported() {
    for (name, rows, file) in [
        ("ToastOven", toaster_chart::GRAPH.rows(), "toaster.qmodel"),
        ("Pelican", pelican_chart::GRAPH.rows(), "pelican.qmodel"),
        ("QHsmTst", qhsmtst_chart::GRAPH.rows(), "qhsmtst.qmodel"),
    ] {
        let path = kept(file);
        let made = to_qmodel(name, rows).unwrap();
        if std::env::var_os("LONGSHORE_REDRAW").is_some_and(|v| v == "1") {
            std::fs::write(&path, &made).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), made, "{file}");
    }
}
