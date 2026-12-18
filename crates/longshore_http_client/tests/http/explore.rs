// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The plain HTTP/1.1 client's pool of two connections, explored: three
//! requests against the in-tree server, under every order of completions
//! and every placing of connect refusals, resets, short sends, partial
//! receives and delays within a budget of faults.
//!
//! Its own test binary: the explorer allocates, so the allocation guard
//! the other HTTP tests install is not here, and neither are their
//! constants.

#[cfg(test)]
use ultrastate_sweep as explore;

/// The explorer keeps a world in an arena this allocator gives it;
/// everything else goes to the system's.
#[cfg(all(test, unix))]
#[global_allocator]
static ALLOC: explore::Arena<std::alloc::System> = explore::Arena::new(std::alloc::System);
#[cfg(test)]
#[path = "explore/pool.rs"]
mod pool;

use explore::{explore, replay, Bounds, ExploreError, ExploreReport, KeptInArena};
use longshore_sim::Faults;
use pool::Pool;
use std::time::Duration;

/// The pool within `faults` faults and `orders` departures from the first
/// order of completions (`None`: any order). The bound on depth is long
/// enough for every request to end by its own timeout.
#[cfg(test)]
fn pool(faults: u32, orders: Option<u32>) -> Pool {
    let bounds = Bounds::new()
        .faults(faults)
        .depth(1_500)
        .timeout(Duration::from_secs(600))
        .states(200_000_000);
    Pool::new(match orders {
        Some(n) => bounds.orders(n),
        None => bounds,
    })
}

/// Explore `scenario` in the arena, print what it covered, and fail with
/// what it found, if anything.
#[cfg(test)]
fn covered<S: KeptInArena>(scenario: &S) -> ExploreReport {
    let report = explore(scenario).unwrap_or_else(|e| panic!("{e}"));
    let test = std::thread::current();
    println!("explore: {}: {report}", test.name().unwrap_or("?"));
    report
}

/// Only partial receives and resets: what it takes to fail inside a body.
#[cfg(test)]
fn receive_faults() -> Faults {
    Faults::NONE.with_partial_recv(100_000).with_reset(100_000)
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn without_faults_up_to_four_departures_from_the_first_order_keep_the_invariants() {
    let report = covered(&pool(0, Some(4)));
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn one_fault_of_any_kind_up_to_three_departures_reaches_its_cases() {
    let report = covered(&pool(1, Some(3)).one_fault_cases());
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn two_faults_of_any_kind_up_to_two_departures_reach_every_case() {
    let report = covered(&pool(2, Some(2)).all_cases());
    assert!(report.states() > 100_000, "{report}");
}

#[test]
#[ignore = "long: one fault in any order (about 0.9 million states); scripts/test-explore.sh --full"]
fn one_fault_of_any_kind_in_any_order_reaches_its_cases() {
    let report = covered(&pool(1, None).one_fault_cases());
    assert!(report.states() > 100_000, "{report}");
}

#[test]
#[ignore = "long: two faults, three departures; scripts/test-explore.sh --full"]
fn two_faults_of_any_kind_up_to_three_departures_reach_every_case() {
    let report = covered(&pool(2, Some(3)).all_cases());
    assert!(report.states() > 100_000, "{report}");
}

#[test]
fn a_list_of_answers_that_breaks_nothing_replays_clean() {
    assert!(replay(&pool(1, Some(1)), &[]).broken().is_empty());
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "http_idle_after_body_reset"),
    ignore = "needs --cfg longshore_mutant=\"http_idle_after_body_reset\""
)]
fn a_connection_left_idle_after_a_body_fails_is_found() {
    let scenario = pool(2, Some(1)).faults(receive_faults());
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, pool::NOT_REUSED, "{failure}");
    assert_eq!(replay(&scenario, answers).broken(), [pool::NOT_REUSED]);
}
