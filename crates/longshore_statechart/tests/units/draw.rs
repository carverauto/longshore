// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The drawing (contract S5, S6): each snapshot in `tests/model` is a
//! machine's drawing under one view, kept and reviewed with the
//! declaration. `LONGSHORE_REDRAW=1` writes them again.

use super::log_chart::{Core, Ev, Log, Sig, State};
use super::{chart, log_chart};
use longshore_statechart::{check_drawing, draw, to_qmodel, Counts, Unhandled, View};
use std::path::PathBuf;

fn kept(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/model")
        .join(name)
}

#[test]
fn the_contracts_example_is_drawn_as_the_contract_has_it() {
    let rows = log_chart::GRAPH.rows();
    assert_eq!(check_drawing(rows, &View::new(), &kept("log.txt")), Ok(()));
}

#[test]
fn a_machine_of_every_kind_of_row_is_drawn() {
    let rows = chart::GRAPH.rows();
    assert_eq!(
        check_drawing(rows, &View::new(), &kept("every.txt")),
        Ok(())
    );
}

#[test]
fn folded_states_hide_their_rows_and_take_the_lines_into_them() {
    let rows = chart::GRAPH.rows();
    let named = View::new().fold(&["s1"]);
    assert_eq!(check_drawing(rows, &named, &kept("every.s1.txt")), Ok(()));
    let top = View::new().level(1);
    assert_eq!(check_drawing(rows, &top, &kept("every.level1.txt")), Ok(()));
    let below = View::new().level(2);
    assert_eq!(
        check_drawing(rows, &below, &kept("every.level2.txt")),
        Ok(())
    );
    // A folded state without a row to hide is marked as any other.
    let leaves = View::new().fold(&["s21", "t"]).level(3);
    assert_eq!(
        check_drawing(rows, &leaves, &kept("every.leaves.txt")),
        Ok(())
    );
}

#[test]
fn briefs_are_left_out_on_request() {
    let rows = log_chart::GRAPH.rows();
    let bare = View::new().briefs(false);
    assert_eq!(check_drawing(rows, &bare, &kept("log.bare.txt")), Ok(()));
}

#[test]
fn counts_stand_after_the_lanes_and_unhandled_pairs_after_the_drawing() {
    let rows = log_chart::GRAPH.rows();
    // Row by row: the count is the row's index, but for the state
    // `scanning` and its choice's `[else]`, which were never taken; and
    // one large enough to pass its eight columns.
    let mut taken: Vec<u64> = (1..=rows.len() as u64).collect();
    taken[7] = 0;
    taken[10] = 0;
    taken[13] = 1_234_567_890;
    let pairs = vec![
        Unhandled::new("closed", "CLOSE", (0, 4), 3),
        Unhandled::new("writing", "OPEN", (3, 0), 1),
    ];
    let counts = Counts::new(taken, pairs);
    let counted = View::new().counts(&counts);
    assert_eq!(
        check_drawing(rows, &counted, &kept("log.counts.txt")),
        Ok(())
    );
}

#[test]
fn a_drawing_is_lines_without_trailing_blanks_each_ended_by_a_line_feed() {
    for view in [View::new(), View::new().level(2), View::new().briefs(false)] {
        let drawn = draw(chart::GRAPH.rows(), &view);
        assert!(drawn.ends_with('\n'));
        assert!(drawn.lines().all(|line| line == line.trim_end()), "{drawn}");
        assert_eq!(drawn, draw(chart::GRAPH.rows(), &view));
    }
}

#[test]
fn a_drawing_that_differs_from_its_file_is_refused_with_the_line() {
    // With the snapshots being written there is nothing to refuse.
    if std::env::var_os("LONGSHORE_REDRAW").is_some_and(|v| v == "1") {
        return;
    }
    let rows = log_chart::GRAPH.rows();
    let other = check_drawing(rows, &View::new(), &kept("log.bare.txt"));
    let said = other.unwrap_err();
    // The lanes stand further right with the briefs: the first line.
    assert!(said.contains("its line 1 differs"), "{said}");
    assert!(said.contains("drawn: Some(\"●"), "{said}");
    assert!(said.contains("kept:  Some(\"●"), "{said}");
    let none = check_drawing(rows, &View::new(), &kept("no-such.txt"));
    assert!(none.unwrap_err().contains("LONGSHORE_REDRAW=1"));
}

#[test]
fn the_examples_machine_runs_as_it_is_drawn() {
    let mut cx = Core::default();
    let mut log = Log::start(&mut cx);
    assert_eq!(log.leaf(), State::closed);
    let graph = &log_chart::GRAPH;
    let open = log.dispatch(&mut cx, &Ev(Sig::OPEN, false));
    assert_eq!(open, Some(graph.find("closed", "OPEN", &[])));
    assert_eq!((log.leaf(), cx.opened), (State::scanning, 1));
    let taken = log.dispatch(&mut cx, &Ev(Sig::ENTRY_READ, true));
    assert_eq!(
        taken,
        Some(graph.find("scanning", "ENTRY_READ", &["chain_holds"]))
    );
    assert_eq!((log.leaf(), cx.entries), (State::scanning, 1));
    let done = log.dispatch(&mut cx, &Ev(Sig::ENTRY_READ, false));
    assert_eq!(done, Some(graph.find("scanning", "ENTRY_READ", &["else"])));
    assert_eq!(log.leaf(), State::writing);
    let synced = log.dispatch(&mut cx, &Ev(Sig::SYNCED, false));
    assert_eq!(synced, Some(graph.find("writing", "SYNCED", &[])));
    assert_eq!(cx.flushed, 1);
    // `FAIL` is `open`'s, taken from `writing`.
    let failed = log.dispatch(&mut cx, &Ev(Sig::FAIL, false));
    assert_eq!(failed, Some(graph.find("open", "FAIL", &[])));
    assert_eq!(log.leaf(), State::closed);
    assert_eq!(log.dispatch(&mut cx, &Ev(Sig::CLOSE, false)), None);
}

/// The export of a machine against the file kept of it.
fn check_export(name: &str, rows: &[longshore_statechart::Row], file: &str) {
    let path = kept(file);
    let made = to_qmodel(name, rows).unwrap();
    if std::env::var_os("LONGSHORE_REDRAW").is_some_and(|v| v == "1") {
        std::fs::write(&path, &made).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), made, "{file}");
}

#[test]
fn a_machine_is_exported_as_a_qmodel_file() {
    check_export("Log", log_chart::GRAPH.rows(), "log.qmodel");
    check_export("Every", chart::GRAPH.rows(), "every.qmodel");
}
