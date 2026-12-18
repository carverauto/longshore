// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cache explored: two clients against a cache of two connections,
//! one reading an object the cache holds twice on one connection, its
//! body sent from the chunk, the other refused and closed, under every
//! order of completions and every placing of refused
//! connects, resets, short sends, cut receives and delays within a budget
//! of faults. Every request ends exactly once, with the cache's whole
//! answer unless a fault broke its connection.
//!
//! And its store explored: both tiers and the log, under every order of
//! completions, with the process killed at any point and started again
//! on the same files. A block found or read is the block asked for, the
//! books agree, and what the log names is there.
//!
//! And its fills (`fills.rs`): requests that read an object which
//! changes underneath, against an origin that stalls and resets.
//!
//! And serving against an origin (`serving_*.rs`): a block evicted while
//! a zero-copy send of it is in flight, a client that hangs up anywhere
//! in its answer, and refusals that reveal nothing of the object.
//!
//! And the modes (`modes*.rs`): an object written through the cache or
//! around it while other clients read it, each read held to its mode's
//! promise.
//!
//! Its own test binary: the explorer allocates, so the allocation guard
//! is not here.

#[cfg(test)]
mod cluster;
#[cfg(test)]
use ultrastate_sweep as explore;

/// The explorer keeps a world in an arena this allocator gives it;
/// everything else goes to the system's.
#[cfg(unix)]
#[global_allocator]
static ALLOC: explore::Arena<std::alloc::System> = explore::Arena::new(std::alloc::System);
#[cfg(test)]
mod fills;
#[cfg(test)]
mod fills_setup;
#[cfg(test)]
mod fills_world;
#[cfg(test)]
mod modes;
#[cfg(test)]
mod modes_drive;
#[cfg(test)]
mod modes_judge;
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
#[cfg(test)]
mod serving_close;
#[cfg(test)]
mod serving_drive;
#[cfg(test)]
mod serving_evict;
#[cfg(test)]
mod serving_io;
#[cfg(test)]
mod serving_refuse;
#[cfg(test)]
mod serving_world;
#[cfg(test)]
mod stage;
#[cfg(test)]
mod stops;
#[cfg(test)]
mod stops_world;
#[cfg(test)]
mod tiers;

use cluster::Cluster;
use explore::{explore, replay, Bounds, ExploreError, ExploreReport, KeptInArena};
use longshore_sim::Faults;
use serving::Serving;
use std::time::Duration;
use stops::{End, Stops};
use tiers::Tiers;

/// An exploration's time limit: `secs` seconds, times the whole number in
/// `LONGSHORE_EXPLORE_TIME_SCALE` if that is set, for a machine slower
/// than the ones the limits were set on (CI's runners). The limit keeps
/// an exploration whose bounds blow up from running on; it says nothing
/// about the space, which is covered or not.
#[cfg(test)]
fn limit(secs: u64) -> Duration {
    let scale = std::env::var("LONGSHORE_EXPLORE_TIME_SCALE")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(1);
    Duration::from_secs(secs) * scale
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

/// The store's scenario across a planned stop, with up to `ends`
/// unplanned ends of the process, each a fault, as `crash` says, the
/// machine going on after the stop as `restart` says, and `orders`
/// departures from the first order of completions and of what a power
/// loss leaves.
#[cfg(test)]
fn stops(ends: u8, (crash, restart): (End, End), orders: u32) -> Stops {
    let bounds = Bounds::new()
        .faults(u32::from(ends))
        .orders(orders)
        .depth(600)
        .timeout(crate::limit(900))
        .states(200_000_000);
    Stops::new(bounds, ends, (crash, restart))
}

/// The store's scenario with up to `kills` kills of the process and
/// `holds` operations held back, each a fault, and `orders` departures
/// from the first order of completions. A run that settles does so in
/// under two hundred steps.
#[cfg(test)]
fn tiers(kills: u8, holds: u8, orders: u32) -> Tiers {
    let bounds = Bounds::new()
        .faults(u32::from(kills) + u32::from(holds))
        .orders(orders)
        .depth(400)
        .timeout(crate::limit(900))
        .states(200_000_000);
    let scenario = Tiers::new(bounds, kills);
    if holds > 0 {
        scenario.held()
    } else {
        scenario
    }
}

/// The two nodes' scenario within `faults` faults and `orders` departures
/// from the first order of completions and of the maps' changes.
#[cfg(test)]
fn cluster(faults: u32, orders: u32) -> Cluster {
    let bounds = Bounds::new()
        .faults(faults)
        .orders(orders)
        .depth(400)
        .timeout(crate::limit(900))
        .states(200_000_000);
    Cluster::new(bounds)
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn two_nodes_whose_maps_change_relay_once_up_to_two_departures_and_reach_their_cases() {
    let report = covered(&cluster(0, 2).relayed_cases());
    assert!(report.states() > 100, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn two_nodes_with_a_reset_or_a_refused_connect_keep_the_invariants() {
    let faults = Faults::NONE
        .with_reset(100_000)
        .with_connect_refused(100_000);
    let report = covered(&cluster(1, 0).faults(faults));
    assert!(report.states() > 100, "{report}");
}

#[test]
fn a_cluster_run_that_breaks_nothing_replays_clean() {
    assert!(replay(&cluster(0, 1), &[]).broken().is_empty());
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "cache_hop_unmarked"),
    ignore = "needs --cfg longshore_mutant=\"cache_hop_unmarked\""
)]
fn a_relay_that_forgets_its_mark_is_found() {
    let scenario = cluster(0, 2);
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, cluster::ONE_HOP, "{failure}");
    assert!(replay(&scenario, answers)
        .broken()
        .contains(&cluster::ONE_HOP));
}

/// The scenario within `faults` faults and `orders` departures from the
/// first order of completions. A run that settles does so in under a
/// hundred steps; one that has not after three hundred never will, the
/// rig's timer keeping it alive.
#[cfg(test)]
fn serving(faults: u32, orders: u32) -> Serving {
    let bounds = Bounds::new()
        .faults(faults)
        .orders(orders)
        .depth(300)
        .timeout(crate::limit(600))
        .states(200_000_000);
    Serving::new(bounds)
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn without_faults_up_to_four_departures_from_the_first_order_keep_the_invariants() {
    let report = covered(&serving(0, 4));
    assert!(report.states() > 100, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn one_fault_of_any_kind_up_to_three_departures_reaches_its_cases() {
    let report = covered(&serving(1, 3).all_cases());
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn two_faults_of_any_kind_up_to_a_departure_keep_the_invariants() {
    // With reads served for real, two faults and two departures were
    // three million states, past ten minutes on eight threads: one
    // departure keeps every pair of faults within a few minutes.
    let report = covered(&serving(2, 1).all_cases());
    assert!(report.states() > 10_000, "{report}");
}

#[test]
fn a_list_of_answers_that_breaks_nothing_replays_clean() {
    assert!(replay(&serving(1, 1), &[]).broken().is_empty());
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "cache_short_send_starts_over"),
    ignore = "needs --cfg longshore_mutant=\"cache_short_send_starts_over\""
)]
fn an_answer_sent_again_from_its_start_after_a_short_send_is_found() {
    // Short sends are all it takes.
    let scenario = serving(1, 1).faults(Faults::NONE.with_short_send(100_000));
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, serving::ONCE, "{failure}");
    assert!(replay(&scenario, answers).broken().contains(&serving::ONCE));
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn the_tiers_up_to_four_departures_from_the_first_order_keep_the_invariants() {
    let report = covered(&tiers(0, 0, 4));
    assert!(report.states() > 100, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn the_tiers_with_a_kill_anywhere_up_to_two_departures_reach_their_cases() {
    let report = covered(&tiers(1, 0, 2).all_cases());
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn the_tiers_with_two_kills_anywhere_keep_the_invariants() {
    // The second kill may fall in the start that follows the first.
    let report = covered(&tiers(2, 0, 0));
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn the_tiers_with_a_kill_and_an_operation_held_back_keep_the_invariants() {
    // A tick completes all that is in flight unless something is held
    // back: only so is the process killed between two operations that
    // were started together, a block's write and an append to the log.
    let report = covered(&tiers(1, 1, 0));
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn the_tiers_with_their_log_rewritten_and_a_kill_anywhere_reach_their_cases() {
    // The log is rewritten whenever it has doubled, several times in a
    // run: the kill falls before, in and after each of them.
    let report = covered(&tiers(1, 0, 0).rewriting());
    assert!(report.states() > 1_000, "{report}");
}

#[test]
fn a_list_of_answers_that_breaks_nothing_of_the_tiers_replays_clean() {
    assert!(replay(&tiers(1, 1, 1), &[]).broken().is_empty());
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "cache_stale_write_believed"),
    ignore = "needs --cfg longshore_mutant=\"cache_stale_write_believed\""
)]
fn a_write_believed_after_its_block_was_dropped_is_found() {
    // No kill: an object that changes while its block is written.
    let scenario = tiers(0, 0, 2);
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, tiers::BOOKS, "{failure}");
    assert!(replay(&scenario, answers).broken().contains(&tiers::BOOKS));
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "cache_log_before_write"),
    ignore = "needs --cfg longshore_mutant=\"cache_log_before_write\""
)]
fn a_block_said_to_the_log_before_it_is_written_is_found() {
    // The write held back, and a kill: after the append, before the
    // write.
    let scenario = tiers(1, 1, 0);
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, tiers::TRUE, "{failure}");
    assert!(replay(&scenario, answers).broken().contains(&tiers::TRUE));
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn a_stop_and_the_start_after_it_in_either_boot_keep_the_invariants() {
    let scenario = stops(0, (End::Kill, End::Either), 3).cases(&stops::CASES[..3]);
    let report = covered(&scenario);
    assert!(report.states() > 100, "{report}");
}

#[test]
fn a_list_of_answers_that_breaks_nothing_of_a_stop_replays_clean() {
    assert!(replay(&stops(1, (End::Either, End::Either), 1), &[])
        .broken()
        .is_empty());
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn a_stop_with_the_process_ended_anywhere_either_way_reaches_its_cases() {
    let scenario = stops(1, (End::Either, End::Either), 1).cases(&stops::CASES);
    let report = covered(&scenario);
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn a_stop_with_power_lost_twice_anywhere_keeps_the_invariants() {
    // The second may fall in the start that follows the first, or after
    // the start that took the mark back has written its chunks again.
    let report = covered(&stops(2, (End::Power, End::Either), 0));
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "cache_start_dir_not_synced"),
    ignore = "needs --cfg longshore_mutant=\"cache_start_dir_not_synced\""
)]
fn a_start_ready_before_its_directory_is_synced_is_found() {
    // A stop, a start that takes its log back, renames its own over it
    // and writes chunks again with the rename not synced, and power
    // lost: the log of the stop is there again, mark and all.
    let scenario = stops(1, (End::Power, End::Kill), 1);
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, stops::TRUE, "{failure}");
    assert!(replay(&scenario, answers).broken().contains(&stops::TRUE));
}
