// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The plain HTTP/1.1 client's pool of two connections, explored: three
//! requests against the in-tree server, under every order of completions
//! and every placing of connect refusals, resets, short sends, partial
//! receives and delays within a budget of faults.
//!
//! Its own test binary: stateright allocates, so the allocation guard the
//! other HTTP tests install is not here, and neither are their constants.

#[cfg(test)]
#[path = "../../../longshore_common/tests/explore/mod.rs"]
#[expect(
    dead_code,
    unused_imports,
    reason = "the explorer is shared by every exploration; this one uses part of it"
)]
mod explore;

/// The snapshot explorer keeps a world in an arena this allocator gives it;
/// everything else goes to the system's.
#[cfg(all(test, unix))]
#[global_allocator]
static ALLOC: explore::arena::Arena<std::alloc::System> = explore::arena::Arena(std::alloc::System);
#[cfg(test)]
#[path = "explore/pool.rs"]
mod pool;

use explore::{check, explore, replay_broken, Bounds, Failure};
use longshore_common::sim::Faults;
use pool::Pool;
use std::time::Duration;

/// The pool within `faults` faults and `orders` departures from the first
/// order of completions (`None`: any order). The bound on steps is long
/// enough for every request to end by its own timeout.
#[cfg(test)]
fn pool(faults: u32, orders: Option<u32>) -> Pool {
    let bounds = Bounds::new()
        .faults(faults)
        .steps(1_500)
        .timeout(Duration::from_secs(600))
        .states(200_000_000);
    Pool::new(match orders {
        Some(n) => bounds.orders(n),
        None => bounds,
    })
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
    let report = explore(&pool(0, Some(4)));
    assert!(report.states > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn one_fault_of_any_kind_up_to_three_departures_reaches_its_cases() {
    let report = explore(&pool(1, Some(3)).one_fault_cases());
    assert!(report.states > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn two_faults_of_any_kind_up_to_two_departures_reach_every_case() {
    let report = explore(&pool(2, Some(2)).all_cases());
    assert!(report.states > 100_000, "{report}");
}

#[test]
#[ignore = "long: one fault in any order (about 0.9 million states); scripts/test-explore.sh --full"]
fn one_fault_of_any_kind_in_any_order_reaches_its_cases() {
    let report = explore(&pool(1, None).one_fault_cases());
    assert!(report.states > 100_000, "{report}");
}

#[test]
#[ignore = "long: two faults, three departures; scripts/test-explore.sh --full"]
fn two_faults_of_any_kind_up_to_three_departures_reach_every_case() {
    let report = explore(&pool(2, Some(3)).all_cases());
    assert!(report.states > 100_000, "{report}");
}

#[test]
fn a_list_of_answers_that_breaks_nothing_replays_clean() {
    assert!(replay_broken(&pool(1, Some(1)), &[]).is_empty());
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "http_idle_after_body_reset"),
    ignore = "needs --cfg longshore_mutant=\"http_idle_after_body_reset\""
)]
fn a_connection_left_idle_after_a_body_fails_is_found() {
    let scenario = pool(2, Some(1)).faults(receive_faults());
    let failure = check(&scenario).unwrap_err();
    let Failure::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, pool::NOT_REUSED, "{failure}");
    assert_eq!(replay_broken(&scenario, answers), [pool::NOT_REUSED]);
}
