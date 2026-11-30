// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The explorations of a multipart upload, bounded by the faults a run may
//! meet, the server's answers not as they should be, and the departures
//! from the first order of completions; the bounds kept for CI are
//! measured in `openspec/changes/add-protocol-explorations/design.md`.

use super::{Uploads, World};
use crate::explore::{explore, replay_broken, Bounds, Scenario, Stepped};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::digest::Digester;
use std::time::Duration;

fn bounds(faults: u32, orders: u32) -> Bounds {
    Bounds::new()
        .faults(faults)
        .orders(orders)
        .timeout(Duration::from_secs(900))
        .states(2_000_000_000)
}

/// At most `bad` of the server's answers not as they should be, `faults`
/// faults of the network, `orders` departures from the first order.
fn uploads(bad: u32, faults: u32, orders: u32) -> Uploads {
    Uploads::new(bad, bounds(faults, orders))
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn every_request_may_misbehave_and_the_upload_keeps_its_promises() {
    let report = explore(&uploads(3, 1, 0));
    assert!(report.states > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn two_faults_and_two_bad_answers_and_the_upload_keeps_its_promises() {
    let report = explore(&uploads(2, 2, 0));
    assert!(report.states > 100_000, "{report}");
}

#[test]
#[ignore = "a long exploration: scripts/test-explore.sh --full"]
fn parts_in_either_order_and_the_upload_keeps_its_promises() {
    let report = explore(&uploads(1, 1, 1));
    assert!(report.states > 100_000, "{report}");
}

#[test]
#[ignore = "a long exploration: scripts/test-explore.sh --full"]
fn two_faults_and_three_bad_answers_and_the_upload_keeps_its_promises() {
    let report = explore(&uploads(3, 2, 0));
    assert!(report.states > 100_000, "{report}");
}

/// One list of answers an exploration printed, replayed:
/// `S3_MULTIPART=<bad>:<faults>:<orders>:0,0,1 cargo test -p longshore_s3
/// --release --test store_s3_explore multipart::tests::replay -- --ignored
/// --nocapture`; it prints what broke and the operations' ends.
#[test]
#[ignore = "replays a list of answers named in S3_MULTIPART"]
fn replay() {
    let spec =
        std::env::var("S3_MULTIPART").expect("S3_MULTIPART=<bad>:<faults>:<orders>:<answers>");
    let p: Vec<&str> = spec.split(':').collect();
    let n = |i: usize| -> u32 { p[i].parse().expect("a bound") };
    let answers: Vec<u16> = p[3]
        .split(',')
        .filter(|a| !a.is_empty())
        .map(|a| a.trim().parse().expect("an answer"))
        .collect();
    let scenario = uploads(n(0), n(1), n(2));
    println!("{:?}", replay_broken(&scenario, &answers));
    let mut w: World = scenario.build(Chooser::scripted(scenario.bounds().script(&answers)));
    while scenario.step(&mut w) == Stepped::Going {}
    println!("{:?}", w.report());
}

/// A run's digest is the same for the same list of answers and another
/// for another: the begin answered as it should be, or with slow down.
#[test]
fn one_list_gives_one_digest_and_another_list_another() {
    let scenario = uploads(1, 1, 0);
    let digest = |answers: &[u16]| {
        let mut w = scenario.build(Chooser::scripted(scenario.bounds().script(answers)));
        let _: Stepped = scenario.step(&mut w);
        let mut d = Digester::new();
        scenario.digest(&w, &mut d);
        d.digest()
    };
    let (normal, refused) = (digest(&[0]), digest(&[1]));
    assert_eq!(normal, digest(&[0]));
    assert_ne!(normal, refused);
}
