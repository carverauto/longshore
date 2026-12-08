// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Rules of the drawing and of the export that the larger machines do
//! not show (contract S5, S6), each on a machine made for it; and a
//! snapshot's refusal when the file is longer, shorter or ends otherwise.

use super::nets_chart::{above, hidden, inner, shapes, ties, touching, Cx, Ev, Sig};
use longshore_statechart::{check_drawing, draw, to_qmodel, Graph, Outcome, View};
use std::path::PathBuf;

fn kept(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/model")
        .join(name)
}

#[test]
fn two_nets_that_meet_on_a_rail_take_two_lanes() {
    let rows = touching::GRAPH.rows();
    assert_eq!(
        check_drawing(rows, &View::new(), &kept("nets.touching.txt")),
        Ok(())
    );
    let mut cx = Cx::default();
    let mut m = touching::Touching::start(&mut cx);
    assert!(m.dispatch(&mut cx, &Ev(Sig::X)).is_some());
    assert_eq!(m.leaf(), touching::State::q);
}

#[test]
fn nets_of_one_length_take_their_lanes_in_the_order_of_their_first_rows() {
    let rows = ties::GRAPH.rows();
    assert_eq!(
        check_drawing(rows, &View::new(), &kept("nets.ties.txt")),
        Ok(())
    );
    // A folded state with no row to hide is marked as any other.
    let folded = View::new().fold(&["q"]);
    assert_eq!(
        check_drawing(rows, &folded, &kept("nets.ties.q.txt")),
        Ok(())
    );
    let mut cx = Cx::default();
    let mut m = ties::Ties::start(&mut cx);
    assert!(m.dispatch(&mut cx, &Ev(Sig::Z)).is_some());
    assert_eq!(m.leaf(), ties::State::y);
}

#[test]
fn a_transition_into_the_history_of_a_hidden_state_joins_the_folded_states_net() {
    let rows = hidden::GRAPH.rows();
    let folded = View::new().fold(&["a"]);
    assert_eq!(
        check_drawing(rows, &folded, &kept("nets.hidden.txt")),
        Ok(())
    );
    let mut cx = Cx::default();
    let mut m = hidden::Hidden::start(&mut cx);
    assert!(m.dispatch(&mut cx, &Ev(Sig::X)).is_some());
    assert!(m.dispatch(&mut cx, &Ev(Sig::B)).is_some());
    assert_eq!(m.leaf(), hidden::State::c);
}

#[test]
fn what_the_format_has_no_like_for_is_exported_in_its_terms() {
    let rows = shapes::GRAPH.rows();
    let made = to_qmodel("Shapes", rows).unwrap();
    let path = kept("nets.shapes.qmodel");
    if std::env::var_os("LONGSHORE_REDRAW").is_some_and(|v| v == "1") {
        std::fs::write(&path, &made).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), made);
    // The machine does what the export says: a guard that holds leaves
    // `X` to the parent, and a choice of `[else]` alone is its outcome.
    let mut cx = Cx {
        holds: true,
        ..Cx::default()
    };
    let mut m = shapes::Shapes::start(&mut cx);
    let passed = m.dispatch(&mut cx, &Ev(Sig::X));
    assert_eq!(passed, Some(shapes::GRAPH.find("a", "X", &[])));
    assert_eq!(m.leaf(), shapes::State::b);
    let mut again = shapes::Shapes::start(&mut cx);
    assert!(again.dispatch(&mut cx, &Ev(Sig::W)).is_some());
    assert_eq!(cx.ran, ["first", "second"]);
    // `K` with the guard holding: the choice under it leaves the event to
    // the parent on both branches, and no state above names it.
    let mut third = shapes::Shapes::start(&mut cx);
    assert_eq!(third.dispatch(&mut cx, &Ev(Sig::K)), None);
    cx.holds = false;
    assert!(third.dispatch(&mut cx, &Ev(Sig::K)).is_some());
    assert_eq!(third.leaf(), shapes::State::b);
}

#[test]
fn a_net_takes_the_innermost_lane_free_over_its_range() {
    // The net into `c` (rows 5 to 10) fits in lane 1, beside the net into
    // `a`, and in lane 0, below the net into `b`: it takes lane 0.
    let rows = inner::GRAPH.rows();
    assert_eq!(
        check_drawing(rows, &View::new(), &kept("nets.inner.txt")),
        Ok(())
    );
    let mut cx = Cx::default();
    let mut m = inner::Inner::start(&mut cx);
    assert!(m.dispatch(&mut cx, &Ev(Sig::X)).is_some());
    assert!(m.dispatch(&mut cx, &Ev(Sig::Z)).is_some());
    assert_eq!(m.leaf(), inner::State::c);
}

#[test]
fn a_net_into_a_history_bears_an_h_from_above_and_from_below() {
    let rows = above::GRAPH.rows();
    assert_eq!(
        check_drawing(rows, &View::new(), &kept("nets.above.txt")),
        Ok(())
    );
    let folded = View::new().fold(&["p"]);
    assert_eq!(
        check_drawing(rows, &folded, &kept("nets.above.p.txt")),
        Ok(())
    );
    let mut cx = Cx::default();
    let mut m = above::Above::start(&mut cx);
    assert!(m.dispatch(&mut cx, &Ev(Sig::X)).is_some());
    assert_eq!(m.leaf(), above::State::q);
}

#[test]
fn a_name_the_format_does_not_take_is_refused() {
    let rows = shapes::GRAPH.rows();
    let said = to_qmodel("A<B> & \"C\" ]]>", rows).unwrap_err();
    assert!(said.contains("is no name of the QModel format"), "{said}");
    assert!(to_qmodel("9lives", rows).is_err());
    assert!(to_qmodel("_ok9", rows).is_ok());
    // A signal's name: one the format does not take, and the format's own
    // trigger of any signal, alone or beside another.
    let signalled = |triggers: &'static [&'static str]| {
        let graph = Graph::<3>::new()
            .top("a", "")
            .place("a", "")
            .on(triggers, Outcome::Internal, "", "")
            .checked();
        to_qmodel("M", graph.rows())
    };
    assert_eq!(signalled(&["OK_1"]).map(|_| ()), Ok(()));
    let unicode = signalled(&["ÉTÉ"]).unwrap_err();
    assert!(unicode.contains("`ÉTÉ` is no name"), "{unicode}");
    assert!(signalled(&["r#A-B"]).is_err());
    for triggers in [&["CATCH_ALL"][..], &["X", "CATCH_ALL"], &["r#CATCH_ALL"]] {
        let refused = signalled(triggers).unwrap_err();
        assert!(
            refused.contains("`CATCH_ALL` is the QModel format's trigger"),
            "{refused}"
        );
    }
}

#[test]
fn a_file_longer_shorter_or_ended_otherwise_is_refused_with_the_line() {
    // With the snapshots being written there is nothing to refuse.
    if std::env::var_os("LONGSHORE_REDRAW").is_some_and(|v| v == "1") {
        return;
    }
    let rows = ties::GRAPH.rows();
    let drawn = draw(rows, &View::new());
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("chart_files");
    std::fs::create_dir_all(&dir).unwrap();
    let refused = |name: &str, text: String| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        check_drawing(rows, &View::new(), &path).unwrap_err()
    };
    let lines = drawn.lines().count();
    let longer = refused("longer.txt", format!("{drawn}one more line\n"));
    assert!(
        longer.contains(&format!("its line {} differs", lines + 1)),
        "{longer}"
    );
    assert!(longer.contains("drawn: None"), "{longer}");
    assert!(
        longer.contains("kept:  Some(\"one more line\\n\")"),
        "{longer}"
    );
    let shorter = refused(
        "shorter.txt",
        drawn.lines().take(2).map(|l| format!("{l}\n")).collect(),
    );
    assert!(shorter.contains("its line 3 differs"), "{shorter}");
    assert!(shorter.contains("kept:  None"), "{shorter}");
    let open = refused("open.txt", drawn.trim_end().to_owned());
    assert!(
        open.contains(&format!("its line {lines} differs")),
        "{open}"
    );
    let empty = refused("empty.txt", String::new());
    assert!(empty.contains("its line 1 differs"), "{empty}");
    assert!(empty.contains("kept:  None"), "{empty}");
}
