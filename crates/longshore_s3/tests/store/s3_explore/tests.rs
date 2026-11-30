// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The explorations of the S3 store. Each is bounded by the calls a run
//! makes and which (its palette), the operations among them, the server's
//! answers not as they should be, and the faults of the network; the bounds
//! kept for CI are measured in
//! `openspec/changes/add-protocol-explorations/design.md`.

use super::{Stores, FAILED, FLIPPED, HOLDS, OPERATIONS, RETRIED, ROTATED, ROTATION, STORED};
use crate::explore::{check, explore, replay_broken, Bounds, Failure, Scenario, Stepped};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::digest::Digester;
use std::time::Duration;

/// Within `faults` faults and the first order of completions, for at most
/// a quarter of an hour; the bound on states, which counts every one
/// generated, is out of the way.
fn bounds(faults: u32) -> Bounds {
    Bounds::new()
        .faults(faults)
        .orders(0)
        .timeout(Duration::from_secs(900))
        .states(2_000_000_000)
}

/// Operations on two keys and time passing: `calls` calls, up to `ops`
/// operations, one answer not as it should be, one fault.
fn operations(calls: usize, ops: usize) -> Stores {
    Stores::new(&OPERATIONS, calls, bounds(1))
        .ops_max(ops)
        .bad_max(1)
        .cases(&[STORED, RETRIED, FAILED, FLIPPED])
}

/// A store while the operator moves to a new key.
fn rotation() -> Stores {
    Stores::new(&ROTATION, 5, bounds(1))
        .ops_max(1)
        .bad_max(1)
        .cases(&[STORED, ROTATED])
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
#[cfg_attr(
    longshore_mutant = "s3_retry_past_limit",
    ignore = "built with a deliberate bug; see the mutant's test"
)]
fn operations_under_faults_end_once_within_their_attempts() {
    let report = explore(&operations(4, 2));
    assert!(report.states > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn a_new_key_signs_nothing_before_the_server_accepts_it() {
    let report = explore(&rotation());
    assert!(report.states > 1_000, "{report}");
}

#[test]
#[ignore = "a long exploration: scripts/test-explore.sh --full"]
fn three_operations_over_five_calls() {
    let report = explore(&operations(5, 3));
    assert!(report.states > 100_000, "{report}");
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "s3_retry_past_limit"),
    ignore = "needs --cfg longshore_mutant=\"s3_retry_past_limit\""
)]
fn an_attempt_past_the_limit_is_found() {
    let scenario = operations(4, 2);
    let failure = check(&scenario).unwrap_err();
    let Failure::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, HOLDS, "{failure}");
    assert_eq!(replay_broken(&scenario, answers), [HOLDS]);
}

/// One list of answers an exploration printed, replayed:
/// `S3_EXPLORE=operations:0,0,1 cargo test -p longshore_s3 --release --test
/// store_s3_explore replay -- --ignored --nocapture`, the exploration
/// `operations` or `rotation`.
#[test]
#[ignore = "replays a list of answers named in S3_EXPLORE"]
fn replay() {
    let named = std::env::var("S3_EXPLORE").expect("S3_EXPLORE=<exploration>:<answers>");
    let (which, list) = named.split_once(':').expect("<exploration>:<answers>");
    let answers: Vec<u16> = list
        .split(',')
        .map(|a| a.trim().parse().expect("an answer"))
        .collect();
    let scenario = match which {
        "operations" => operations(4, 2),
        "rotation" => rotation(),
        other => panic!("no exploration {other}"),
    };
    let mut w = scenario.build(Chooser::scripted(scenario.bounds().script(&answers)));
    while scenario.step(&mut w) == Stepped::Going {}
    println!("broken: {:?}", w.broken());
}

/// A run's digest is the same for the same list of answers and another for
/// another: a store first, or time let pass.
#[test]
fn one_list_gives_one_digest_and_another_list_another() {
    let scenario = operations(4, 2);
    let digest = |answers: &[u16]| {
        let mut w = scenario.build(Chooser::scripted(scenario.bounds().script(answers)));
        let _: Stepped = scenario.step(&mut w);
        let mut d = Digester::new();
        scenario.digest(&w, &mut d);
        d.digest()
    };
    let (store, settle) = (digest(&[0, 0, 0]), digest(&[3]));
    assert_eq!(store, digest(&[0, 0, 0]));
    assert_eq!(settle, digest(&[3]));
    assert_ne!(store, settle);
}
