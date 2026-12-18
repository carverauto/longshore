// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The real mailbox on one thread, through every order of its calls within
//! the reference's bounds: two callers with `call` futures polled by hand,
//! a raw caller with a tag, one stop, and a receiver that takes, answers
//! and closes. After every call its result must be the reference's for the
//! same calls in the same order. This checks the order of calls; the
//! memory orderings of the atomics are the `loom` tests' to check.

#[cfg(test)]
use ultrastate_sweep as explore;

/// The explorer keeps a world in an arena this allocator gives it;
/// everything else goes to the system's.
#[cfg(all(test, unix))]
#[global_allocator]
static ALLOC: explore::Arena<std::alloc::System> = explore::Arena::new(std::alloc::System);
#[cfg(test)]
#[path = "reference.rs"]
#[expect(
    dead_code,
    reason = "the reference is shared; this exploration uses part of it"
)]
mod reference;
#[cfg(test)]
#[path = "explore/world.rs"]
mod world;

use explore::{explore, replay, Bounds, ExploreError, ExploreReport, KeptInArena};
use world::{Calls, SAME};

#[cfg(test)]
fn calls() -> Calls {
    Calls::new(Bounds::new().faults(0).depth(200).repeats_allowed())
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

#[test]
#[cfg_attr(
    longshore_mutant = "mailbox_double_stop",
    ignore = "built with a deliberate bug; see the mutant's test"
)]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn every_order_of_calls_on_the_real_mailbox_gives_the_references_results() {
    let report = covered(&calls());
    assert!(report.states() > 1_000, "{report}");
}

#[test]
fn a_list_of_answers_that_breaks_nothing_replays_clean() {
    assert!(replay(&calls(), &[]).broken().is_empty());
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "mailbox_double_stop"),
    ignore = "needs --cfg longshore_mutant=\"mailbox_double_stop\""
)]
fn a_stop_delivered_twice_is_found() {
    let failure = explore(&calls().without_cases()).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, SAME, "{failure}");
    assert_eq!(replay(&calls().without_cases(), answers).broken(), [SAME]);
}
