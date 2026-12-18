// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The explorations of a TLS stream pair, bounded by the faults a run may
//! meet and the departures from the first order of completions; the
//! bounds kept for CI are measured in
//! `openspec/changes/add-protocol-explorations/design.md`.

use super::{Pairs, FINISHED, FLIPPED_AFTER, FLIPPED_DURING, HOLDS, NETWORK, RESET};
use crate::covered;
use crate::explore::{self, explore_replayed, Bounds, ExploreError, Scenario, Stepped};
use crate::key_update::KeyUpdatePairs;
use longshore_sim::choose::Chooser;
use std::time::Duration;

fn bounds(faults: u32, orders: u32) -> Bounds {
    Bounds::new()
        .faults(faults)
        .orders(orders)
        .depth(400)
        .timeout(Duration::from_secs(900))
        .states(2_000_000_000)
}

/// Faults of any kind, and a run's first order of completions departed
/// from at most `orders` times.
fn network(faults: u32, orders: u32) -> Pairs {
    Pairs::new(NETWORK, bounds(faults, orders)).cases(&[
        FINISHED,
        FLIPPED_DURING,
        FLIPPED_AFTER,
        RESET,
    ])
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
#[cfg_attr(
    longshore_mutant = "tls_flip_delivered",
    ignore = "built with a deliberate bug; see the mutant's test"
)]
fn two_faults_and_a_departure_deliver_what_was_sent_or_fail() {
    let report = covered(&network(2, 1));
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
#[cfg_attr(
    longshore_mutant = "tls_flip_delivered",
    ignore = "built with a deliberate bug; see the mutant's test"
)]
fn three_faults_deliver_what_was_sent_or_fail() {
    let report = covered(&network(3, 0));
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[ignore = "a long exploration: scripts/test-explore.sh --full"]
fn three_faults_and_a_departure_deliver_what_was_sent_or_fail() {
    let report = covered(&network(3, 1));
    assert!(report.states() > 100_000, "{report}");
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "tls_flip_delivered"),
    ignore = "needs --cfg longshore_mutant=\"tls_flip_delivered\""
)]
fn a_record_failing_authentication_delivered_is_found() {
    let scenario = network(1, 0);
    let failure = explore_replayed(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, HOLDS, "{failure}");
    assert_eq!(explore::replay(&scenario, answers).broken(), [HOLDS]);
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
#[cfg_attr(
    any(
        longshore_mutant = "tls_flip_delivered",
        longshore_mutant = "tls_key_update_ignored",
        longshore_mutant = "tls_key_update_no_reply",
    ),
    ignore = "built with a deliberate bug; see the mutant's test"
)]
fn key_update_under_faults_rotates_both_directions_or_fails() {
    let scenario = KeyUpdatePairs::new(NETWORK, bounds(2, 0)).cases(&[
        FINISHED,
        FLIPPED_DURING,
        FLIPPED_AFTER,
        RESET,
    ]);
    let report = covered(&scenario);
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "tls_key_update_ignored"),
    ignore = "needs --cfg longshore_mutant=\"tls_key_update_ignored\""
)]
fn an_ignored_key_update_is_found() {
    let scenario = KeyUpdatePairs::new(NETWORK, bounds(0, 0));
    let failure = explore_replayed(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, HOLDS, "{failure}");
    assert_eq!(explore::replay(&scenario, answers).broken(), [HOLDS]);
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "tls_key_update_no_reply"),
    ignore = "needs --cfg longshore_mutant=\"tls_key_update_no_reply\""
)]
fn an_unanswered_key_update_request_is_found() {
    let scenario = KeyUpdatePairs::new(NETWORK, bounds(0, 0));
    let failure = explore_replayed(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, HOLDS, "{failure}");
    assert_eq!(explore::replay(&scenario, answers).broken(), [HOLDS]);
}

/// One list of answers an exploration printed, replayed:
/// `TLS_EXPLORE=<faults>:<orders>:0,0,1 cargo test -p longshore_stream
/// --release --features seeded-tls --test stream_tls_explore replay
/// -- --ignored --nocapture`.
#[test]
#[ignore = "replays a list of answers named in TLS_EXPLORE"]
fn replay() {
    let spec = std::env::var("TLS_EXPLORE").expect("TLS_EXPLORE=<faults>:<orders>:<answers>");
    let mut parts = spec.splitn(3, ':');
    let mut number = || -> u32 { parts.next().and_then(|n| n.parse().ok()).expect("a bound") };
    let (faults, orders) = (number(), number());
    let answers: Vec<u16> = spec
        .rsplit(':')
        .next()
        .unwrap_or("")
        .split(',')
        .filter(|a| !a.is_empty())
        .map(|a| a.trim().parse().expect("an answer"))
        .collect();
    println!(
        "{:?}",
        explore::replay(&network(faults, orders), &answers).broken()
    );
}

/// A run's digest is the same for the same list of answers and another for
/// another: a handshake as it should go, or its first send cut short.
#[test]
fn one_list_gives_one_digest_and_another_list_another() {
    let scenario = network(1, 0);
    let digest = |answers: &[u16]| {
        let mut w = scenario.build(Chooser::scripted(scenario.bounds().script(answers)));
        for _ in 0..3 {
            let _: Stepped = scenario.step(&mut w);
        }
        let mut d = explore::Digester::new();
        scenario.digest(&w, &mut d);
        d.digest()
    };
    let (clean, cut) = (digest(&[]), digest(&[0, 1]));
    assert_eq!(clean, digest(&[]));
    assert_eq!(cut, digest(&[0, 1]));
    assert_ne!(clean, cut);
}
