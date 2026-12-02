// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Every point of a planned stop and of the start after it, with the
//! machine's power lost there or the process killed, and what the start
//! after that finds: beside the kills of a stop and the power losses of
//! a start in the tests of each.

use crate::deck::Deck;
use crate::restoring::stopped;
use crate::saving::{cached, chunk, sizes, warm};
use crate::scripted::Scripted;
use longshore_common::sim::PlacedFault;
use longshore_s3_cache::store::{DiskState, StoreEvent, Version};

/// A deck warm with four blocks, a stop of all four begun and run for at
/// most `ticks` ticks.
fn stopping(ticks: usize) -> (Deck<Scripted>, Version) {
    let (mut d, v) = warm();
    d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
    d.ticks = ticks;
    assert_eq!(d.save(), Ok(()));
    d.settle();
    (d, v)
}

/// Ticks a stop of four blocks takes.
fn stop_ticks() -> usize {
    let (d, _) = stopping(1_000);
    assert_eq!(d.s.store.disk_state(), DiskState::Stopped);
    1_000 - d.ticks
}

#[test]
fn power_lost_at_any_point_of_a_stop_leaves_every_block_or_none() {
    let ticks = stop_ticks();
    assert!(ticks > 12, "{ticks} ticks to stop");
    let (mut all, mut none) = (0, 0);
    for lost in 0..=ticks {
        let (d, v) = stopping(lost);
        let ended = d.s.store.disk_state() == DiskState::Stopped;
        let mut next = d.rebooted(sizes(), Scripted::default());
        next.open();
        // Without its mark a log is not taken back in another boot; with
        // it, everything it names was synced before.
        match cached(&mut next, v).len() {
            4 => all += 1,
            0 => none += 1,
            some => panic!("lost after {lost} ticks: {some} blocks"),
        }
        assert!(!ended || all > 0, "a stop that ended, and nothing found");
    }
    // The mark is the last thing written: only then is there anything.
    assert!(all >= 1 && none >= 12, "{all} with all, {none} with none");
}

#[test]
fn a_kill_at_any_point_of_the_start_after_a_stop_loses_at_most_what_was_in_memory() {
    for rebooted in [false, true] {
        let start = |ticks: usize| {
            let (d, v) = stopped();
            let mut second = if rebooted {
                d.rebooted(sizes(), Scripted::default())
            } else {
                d.killed(sizes(), Scripted::default())
            };
            second.ticks = ticks;
            second.start_open().unwrap();
            second.settle();
            (second, v)
        };
        let (whole, _) = start(1_000);
        let ticks = 1_000 - whole.ticks;
        assert!(ticks > 12, "{ticks} ticks to start after a stop");
        let (mut every, mut fewer) = (0, 0);
        for kill in 0..=ticks {
            let (second, v) = start(kill);
            // What the second start had brought back to memory goes with
            // its process, once the log has heard that its chunk is free;
            // every other block the third has, as itself.
            let back = second.s.store.memory_blocks();
            let mut third = second.killed(sizes(), Scripted::default());
            third.open();
            let found = cached(&mut third, v).len();
            assert!(found + back >= 4, "rebooted: {rebooted}, killed at {kill}");
            if found == 4 {
                every += 1;
            } else {
                fewer += 1;
            }
        }
        assert!(
            every >= 8 && fewer >= 2,
            "{every} with every block, {fewer} with fewer"
        );
    }
}

#[test]
fn each_step_of_a_stop_that_fails_leaves_every_block_or_none_after_a_reboot() {
    // Operations are numbered from the simulator's first: those of the
    // start and of the fills are passed, and then come the stop's.
    let (mut failed, mut all, mut none) = (0, 0, 0);
    for failing in 1..400 {
        let (mut d, v) = warm();
        d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
        d.io.place_disk_fault(failing, PlacedFault::Fail);
        assert_eq!(d.save(), Ok(()));
        d.settle();
        let events = d.take();
        if d.io.disk_fault_counters().placed_fail() == 0 {
            if failed == 0 {
                continue;
            }
            break;
        }
        failed += 1;
        let saved = events.iter().find_map(|event| match event {
            StoreEvent::Saved { blocks } => Some(*blocks as usize),
            StoreEvent::DiskReady
            | StoreEvent::DiskOff { .. }
            | StoreEvent::DiskReadOnly { .. }
            | StoreEvent::Read { .. } => None,
        });
        let mut next = d.rebooted(sizes(), Scripted::default());
        next.open();
        let found = cached(&mut next, v).len();
        // A stop that ended has what it sent to disk, but for the one
        // block whose write failed: that was dropped, and the stop went
        // on. One that did not end has no mark, and after a reboot
        // nothing.
        match saved {
            Some(sent) => assert!(found == sent || found + 1 == sent, "operation {failing}"),
            None => assert_eq!(found, 0, "operation {failing}"),
        }
        if found > 0 {
            all += 1;
        } else {
            none += 1;
        }
    }
    assert!(failed > 20, "a stop of {failed} operations");
    assert!(all >= 4 && none >= 8, "{all} with blocks, {none} with none");
}
