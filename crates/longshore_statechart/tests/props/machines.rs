// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Each machine declared for the tests, run beside the interpreter of
//! its rows through random signals and random guard outcomes: the same
//! outcome's row, the same leaf, the same actions in the same order with
//! the same effects, and in the end the same counts.

use super::interp::Interp;
use super::worlds::{Deep, Every, Lamp, Log, Pelican, QHsmTst, Subject, Toaster};
use hegel::generators as gs;
use hegel::TestCase;
use longshore_statechart::Tran;

/// One run of the machine `S` beside the interpreter.
fn held<S: Subject>(tc: &TestCase) {
    S::reset();
    let rows = S::rows();
    let (mut real_cx, mut model_cx) = (S::Cx::default(), S::Cx::default());
    let mut real = S::start(&mut real_cx);
    let mut model = Interp::start(rows, &mut model_cx);
    assert_eq!(S::leaf(&real), model.leaf_name());
    assert_eq!(format!("{real_cx:?}"), format!("{model_cx:?}"));
    let steps = tc.draw(gs::integers::<u32>().min_value(0).max_value(60));
    for step in 0..steps {
        let bits = tc.draw(gs::integers::<u8>());
        S::shake(&mut real_cx, bits);
        S::shake(&mut model_cx, bits);
        let signal = tc.draw(
            gs::integers::<usize>()
                .min_value(0)
                .max_value(S::signals() - 1),
        );
        let (name, ev) = S::event(signal, tc.draw(gs::booleans()));
        let before = model.leaf_name();
        let took = S::dispatch(&mut real, &mut real_cx, &ev).map(Tran::row);
        let should = model.dispatch(&mut model_cx, name, &ev);
        assert_eq!(took, should, "step {step}: `{name}` in `{before}`");
        assert_eq!(
            S::leaf(&real),
            model.leaf_name(),
            "step {step}: `{name}` in `{before}`"
        );
        assert_eq!(
            format!("{real_cx:?}"),
            format!("{model_cx:?}"),
            "step {step}: `{name}` in `{before}`"
        );
        assert!(model.active_is_the_path_to_the_leaf());
    }
    // Counter by counter (S4).
    let counted = S::counted();
    assert_eq!(counted.rows, model.counts);
    let pairs: Vec<(&str, &str, u64)> = counted
        .unhandled
        .iter()
        .map(|u| (u.leaf, u.signal, u.count))
        .collect();
    let mut should: Vec<(usize, &str, u64)> = model
        .unhandled
        .iter()
        .map(|((leaf, signal), count)| (*leaf, signal.as_str(), *count))
        .collect();
    // In model order of the leaf, then by the signal's index.
    should.sort_by_key(|&(leaf, signal, _)| {
        let index = (0..S::signals()).find(|&i| S::event(i, false).0 == signal);
        (leaf, index)
    });
    let named: Vec<(&str, &str, u64)> = should
        .iter()
        .map(|&(leaf, signal, count)| (rows[leaf].name, signal, count))
        .collect();
    assert_eq!(pairs, named);
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 600)]
fn the_machine_of_every_kind_does_what_its_rows_say(tc: TestCase) {
    held::<Every>(&tc);
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 300)]
fn the_lamp_does_what_its_rows_say(tc: TestCase) {
    held::<Lamp>(&tc);
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 300)]
fn the_log_does_what_its_rows_say(tc: TestCase) {
    held::<Log>(&tc);
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 300)]
fn the_toaster_does_what_its_rows_say(tc: TestCase) {
    held::<Toaster>(&tc);
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 600)]
fn the_pelican_crossing_does_what_its_rows_say(tc: TestCase) {
    held::<Pelican>(&tc);
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 600)]
fn qhsmtst_does_what_its_rows_say(tc: TestCase) {
    held::<QHsmTst>(&tc);
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 200)]
fn the_machine_at_the_limits_does_what_its_rows_say(tc: TestCase) {
    held::<Deep>(&tc);
}
