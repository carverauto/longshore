// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cache explored: two clients against a cache of two connections,
//! under every order of completions and every placing of refused
//! connects, resets, short sends, cut receives and delays within a budget
//! of faults. Every request ends exactly once, with the cache's whole
//! answer unless a fault broke its connection.
//!
//! Its own test binary: stateright allocates, so the allocation guard is
//! not here.

#[cfg(test)]
#[path = "../../../longshore_common/tests/explore/mod.rs"]
#[expect(
    dead_code,
    unused_imports,
    reason = "the explorer is shared by every exploration; this one uses part of it"
)]
mod explore;
#[cfg(test)]
#[path = "../common/peer.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests, the allocation test and the exploration; each uses part of it"
)]
mod peer;
#[cfg(test)]
#[path = "../common/rig.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests, the allocation test and the exploration; each uses part of it"
)]
mod rig;
#[cfg(test)]
mod serving;

use explore::{check, explore, replay_broken, Bounds, Failure};
use longshore_common::sim::Faults;
use serving::Serving;
use std::time::Duration;

/// The scenario within `faults` faults and `orders` departures from the
/// first order of completions. A run that settles does so in under a
/// hundred steps; one that has not after three hundred never will, the
/// rig's timer keeping it alive.
#[cfg(test)]
fn serving(faults: u32, orders: u32) -> Serving {
    let bounds = Bounds::new()
        .faults(faults)
        .orders(orders)
        .steps(300)
        .timeout(Duration::from_secs(600))
        .states(200_000_000);
    Serving::new(bounds)
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn without_faults_up_to_four_departures_from_the_first_order_keep_the_invariants() {
    let report = explore(&serving(0, 4));
    assert!(report.states > 100, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn one_fault_of_any_kind_up_to_three_departures_reaches_its_cases() {
    let report = explore(&serving(1, 3).all_cases());
    assert!(report.states > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn two_faults_of_any_kind_up_to_two_departures_keep_the_invariants() {
    let report = explore(&serving(2, 2).all_cases());
    assert!(report.states > 10_000, "{report}");
}

#[test]
fn a_list_of_answers_that_breaks_nothing_replays_clean() {
    assert!(replay_broken(&serving(1, 1), &[]).is_empty());
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "cache_short_send_starts_over"),
    ignore = "needs --cfg longshore_mutant=\"cache_short_send_starts_over\""
)]
fn an_answer_sent_again_from_its_start_after_a_short_send_is_found() {
    // Short sends are all it takes.
    let scenario = serving(1, 1).faults(Faults::NONE.with_short_send(100_000));
    let failure = check(&scenario).unwrap_err();
    let Failure::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, serving::ONCE, "{failure}");
    assert!(replay_broken(&scenario, answers).contains(&serving::ONCE));
}
