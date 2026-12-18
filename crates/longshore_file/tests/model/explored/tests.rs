// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The explorations of the file model. Each is bounded by the operations a
//! run takes and which (its palette), the faults it may meet, and the
//! departures from the first order of completions; the bounds kept for CI
//! are measured in `openspec/changes/add-protocol-explorations/design.md`.

use super::super::explore::{
    self, explore, Bounds, ExploreError, ExploreReport, KeptInArena, Scenario, Stepped,
};
use super::super::world::Campaign;
use super::{
    Files, CONTRACT, DURABILITY, DURABLE_IN_FLIGHT, IN_FLIGHT, POISONED, POWER, ROOM, SEQUENCE,
    WAITED,
};
use longshore_sim::choose::Chooser;
use std::time::Duration;

/// Within `faults` faults and the first order of completions, for at most
/// a quarter of an hour. The bound on states is set out of the way.
fn bounds(faults: u32) -> Bounds {
    Bounds::new()
        .faults(faults)
        .orders(0)
        .timeout(Duration::from_secs(900))
        .states(2_000_000_000)
}

/// Explore `scenario` in the arena, print what it covered, and fail with
/// what it found, if anything.
fn covered<S: KeptInArena>(scenario: &S) -> ExploreReport {
    let report = explore(scenario).unwrap_or_else(|e| panic!("{e}"));
    let test = std::thread::current();
    println!("explore: {}: {report}", test.name().unwrap_or("?"));
    report
}

/// Durability: each operation run to its end, a sync may fail, and every
/// run ends with the power lost.
fn durability(ops: usize) -> Files {
    Files::new(Campaign::SyncFails, ops, bounds(1))
        .palette(&DURABILITY)
        .settle_each()
        .power_at_end()
        .cases(&[POWER, POISONED])
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
#[cfg_attr(
    longshore_mutant = "file_sync_reports_unsynced",
    ignore = "built with a deliberate bug; see the mutant's test"
)]
fn a_failed_sync_promises_nothing_and_a_power_loss_keeps_what_was_promised() {
    let report = covered(&durability(4));
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn every_operation_in_flight_on_a_clean_disk_keeps_the_contract() {
    let scenario = Files::new(Campaign::Clean, 3, bounds(0)).cases(&[WAITED, SEQUENCE]);
    let report = covered(&scenario);
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn reported_faults_in_flight_keep_the_contract() {
    let scenario = Files::new(Campaign::Reported, 3, bounds(1)).palette(&IN_FLIGHT);
    let report = covered(&scenario);
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn a_power_loss_in_flight_ends_its_tickets_and_lets_go_of_its_holds() {
    let scenario = Files::new(Campaign::PowerLoss, 3, bounds(1))
        .palette(&IN_FLIGHT)
        .cases(&[POWER]);
    let report = covered(&scenario);
    assert!(report.states() > 10_000, "{report}");
}

/// Durability with work in flight together: files and directories opened,
/// written and synced while the backend turns, and the power lost.
fn durable_in_flight(ops: usize) -> Files {
    Files::new(Campaign::PowerLoss, ops, bounds(1))
        .palette(&DURABLE_IN_FLIGHT)
        .cases(&[POWER])
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn a_power_loss_with_durable_work_in_flight_keeps_what_was_promised() {
    let report = covered(&durable_in_flight(4));
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[ignore = "a long exploration: scripts/test-explore.sh --full"]
fn a_power_loss_with_durable_work_in_flight_over_five_operations() {
    let report = covered(&durable_in_flight(5));
    assert!(report.states() > 100_000, "{report}");
}

#[test]
#[ignore = "a long exploration: scripts/test-explore.sh --full"]
fn durability_over_five_operations() {
    let report = covered(&durability(5));
    assert!(report.states() > 100_000, "{report}");
}

#[test]
#[ignore = "a long exploration: scripts/test-explore.sh --full"]
fn durability_with_every_size_and_option() {
    let report = covered(&durability(3).wide());
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[ignore = "a long exploration: scripts/test-explore.sh --full"]
fn every_operation_over_four_steps_on_a_clean_disk() {
    let report = covered(&Files::new(Campaign::Clean, 4, bounds(0)));
    assert!(report.states() > 100_000, "{report}");
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "file_sync_reports_unsynced"),
    ignore = "needs --cfg longshore_mutant=\"file_sync_reports_unsynced\""
)]
fn a_failed_sync_reported_done_is_found() {
    let scenario = durability(4);
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, CONTRACT, "{failure}");
    assert_eq!(explore::replay(&scenario, answers).broken(), [CONTRACT]);
    let why = super::last_failure().unwrap_or_default();
    assert!(why.contains("F8"), "{why}");
}

/// A disk that keeps one unsynced write: a run that writes twice before a
/// sync makes the first durable for want of room, which no power loss can
/// undo, and the exploration fails instead of claiming the runs that lose it.
#[test]
fn a_list_of_unsynced_writes_too_small_fails_the_exploration() {
    let scenario = durability(4).log(1);
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, ROOM, "{failure}");
    assert_eq!(explore::replay(&scenario, answers).broken(), [ROOM]);
}

/// One list of answers an exploration printed, replayed as an ordinary run
/// that prints every step:
/// `FILE_EXPLORE=durability:0,0,1 cargo test -p longshore_file --release
/// --test file_model replay -- --ignored --nocapture`, with the
/// exploration one of `durability`, `every`, `reported`, `power` or
/// `durable`.
#[test]
#[ignore = "replays a list of answers named in FILE_EXPLORE"]
fn replay() {
    let named = std::env::var("FILE_EXPLORE").expect("FILE_EXPLORE=<exploration>:<answers>");
    let (which, list) = named.split_once(':').expect("<exploration>:<answers>");
    let answers: Vec<u16> = list
        .split(',')
        .map(|a| a.trim().parse().expect("an answer"))
        .collect();
    let scenario = match which {
        "durability" => durability(4),
        "every" => Files::new(Campaign::Clean, 3, bounds(0)),
        "reported" => Files::new(Campaign::Reported, 3, bounds(1)).palette(&IN_FLIGHT),
        "power" => Files::new(Campaign::PowerLoss, 3, bounds(1)).palette(&IN_FLIGHT),
        "durable" => durable_in_flight(4),
        other => panic!("no exploration {other}"),
    };
    let replayed = explore::replay(&scenario.traced(), &answers);
    println!(
        "broken: {:?}; why: {:?}",
        replayed.broken(),
        super::last_failure()
    );
}

/// A run's digest is the same for the same list of answers, whatever ran
/// before it on the thread, and another for another list: opening a file
/// first or writing to none.
#[test]
fn one_list_gives_one_digest_and_another_list_another() {
    let scenario = durability(2);
    let digest = |answers: &[u16]| {
        let chooser = Chooser::scripted(scenario.bounds().script(answers));
        let mut w = scenario.build(chooser);
        while scenario.step(&mut w) == Stepped::Going {}
        let mut d = explore::Digester::new();
        scenario.digest(&w, &mut d);
        d.digest()
    };
    let (open, write) = (digest(&[0, 0]), digest(&[1, 0]));
    assert_eq!(open, digest(&[0, 0]));
    assert_eq!(write, digest(&[1, 0]));
    assert_ne!(open, write);
}
