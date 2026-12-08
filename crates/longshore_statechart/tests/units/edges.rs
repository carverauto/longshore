// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The edges of the crate's public surface a declaration through
//! `statechart!` never reaches: a graph built by hand, counters asked of
//! a signal past the last, a raw name exported, and the options a coverage
//! run is handed.

use longshore_statechart::{to_qmodel, Counts, Cover, Coverage, Graph, Memory, Outcome};
use std::path::PathBuf;

/// One state, `s`, entered by the machine's initial transition.
const ONE: Graph<2> = Graph::<2>::new().top("s", "").place("s", "").checked();

#[test]
fn a_raw_machine_name_is_exported_without_its_r_hash() {
    let made = to_qmodel("r#loop", ONE.rows()).unwrap();
    assert!(
        made.contains("<class name=\"loop\" super=\"QHsm\">"),
        "{made}"
    );
    assert!(made.contains("The machine loop,"), "{made}");
    assert!(!made.contains("r#"), "{made}");
}

#[test]
fn a_signal_past_the_last_is_no_other_leafs() {
    // Two leaves of two signals each.
    let cover = Cover::<2, 4>::new(|_| "SIG");
    // Leaf 0, signal 2 of 2: past the last, it would be leaf 1's signal 0.
    cover.miss(0, 2, 2);
    assert_eq!(cover.missed(1, 0, 2), 0);
    assert_eq!(cover.missed(0, 2, 2), 0);
    // A place past what `usize` holds is no place, and no overflow.
    cover.miss(2, 1, usize::MAX);
    assert_eq!(cover.missed(2, 1, usize::MAX), 0);
    cover.miss(1, 1, 2);
    assert_eq!(cover.missed(1, 1, 2), 1);
}

#[test]
fn what_was_never_taken_of_a_graph_not_yet_full_is_its_rows() {
    // Room for three rows, two built: never `checked`, as a graph a
    // caller is still building.
    let partial = Graph::<3>::new().top("s", "").place("s", "");
    let never = Counts::new(Vec::new(), Vec::new()).never(&partial);
    assert_eq!(
        never.len(),
        partial.rows().iter().filter(|r| r.counted()).count()
    );
}

#[test]
#[should_panic(expected = "only the machine's initial transition may stand before its first state")]
fn a_transition_before_the_first_state_is_refused() {
    let _refused = Graph::<2>::new()
        .on(&["A"], Outcome::Target, "s", "")
        .place("s", "")
        .checked();
}

#[test]
#[should_panic(expected = "only the machine's initial transition may stand before its first state")]
fn a_history_before_the_first_state_is_refused() {
    let _refused = Graph::<3>::new()
        .top("s", "")
        .recall(Memory::Shallow, "s")
        .place("s", "")
        .checked();
}

#[test]
#[should_panic(expected = "state `s` has a row that names no state to lead to")]
fn an_initial_transition_to_no_state_is_refused() {
    let _refused = Graph::<4>::new()
        .top("s", "")
        .place("s", "")
        .begin("", "")
        .place("t", "s")
        .checked();
}

#[test]
#[should_panic(expected = "state `s` has a row that names no state to lead to")]
fn a_history_with_no_default_is_refused() {
    let _refused = Graph::<5>::new()
        .top("s", "")
        .place("s", "")
        .begin("t", "")
        .recall(Memory::Deep, "")
        .place("t", "s")
        .checked();
}

#[test]
#[should_panic(expected = "state `s` has a row that names no state to lead to")]
fn a_transition_into_the_history_of_no_state_is_refused() {
    let _refused = Graph::<3>::new()
        .top("s", "")
        .place("s", "")
        .on(&["A"], Outcome::History, "", "")
        .checked();
}

#[test]
#[should_panic(expected = "the machine's initial transition leads to no state")]
fn a_machine_whose_initial_transition_leads_nowhere_is_refused() {
    let _refused = Graph::<2>::new().top("", "").place("s", "").checked();
}

/// The models a coverage run handed `args` runs, of `a` and `b`.
fn ran(args: &[&str]) -> Vec<&'static str> {
    let cover = Cover::<2, 0>::new(|_| "SIG");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("chart_edges");
    let mut run =
        Coverage::new("one", &ONE, &cover, dir).only(args.iter().map(ToString::to_string));
    ["a", "b"]
        .into_iter()
        .filter(|m| run.model(m, &[], || {}).is_some())
        .collect()
}

#[test]
fn a_coverage_run_passes_over_the_harness_options_and_their_values() {
    assert_eq!(ran(&[]), ["a", "b"]);
    assert_eq!(ran(&["b"]), ["b"]);
    // The shuffle's seed is the option's value, not a model's name.
    assert_eq!(ran(&["--shuffle", "--shuffle-seed", "42"]), ["a", "b"]);
    // A value that reads as an option takes no value of its own.
    assert_eq!(ran(&["--skip", "--format", "a"]), ["a"]);
    assert_eq!(ran(&["--format=terse", "b"]), ["b"]);
}
