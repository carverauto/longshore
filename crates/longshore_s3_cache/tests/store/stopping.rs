// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A planned stop that does not go well: a sync that fails, each of
//! its operations failed in turn, a kill at every tick of it, and what
//! the drives hold of it after a power loss.

use crate::deck::Deck;
use crate::saving::{cached, chunk, found, sizes, warm};
use crate::scripted::Scripted;
use longshore_common::sim::{DiskFaults, PlacedFault};
use longshore_s3_cache::store::{DiskState, FileError, StoreEvent};

/// How many file operations a start on new files is.
fn start_ops() -> u64 {
    for n in 1..64 {
        let mut d = Deck::closed(sizes(), Scripted::default(), 1);
        d.io.place_disk_fault(n, PlacedFault::Fail);
        d.start_open().unwrap();
        d.settle();
        if d.io.disk_fault_counters().placed_fail() == 0 {
            return n - 1;
        }
    }
    panic!("a start that never ends");
}

#[test]
fn a_sync_that_fails_ends_the_stop_with_no_mark() {
    let (mut d, v) = warm();
    d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
    d.io.set_disk_faults(DiskFaults::NONE.with_sync_fail(1_000_000));
    assert_eq!(d.save(), Ok(()));
    d.settle();
    let events = d.take();
    assert!(
        matches!(
            events[..],
            [StoreEvent::DiskReadOnly {
                why: FileError::SyncFailed { .. }
            }]
        ),
        "{events:?}"
    );
    assert_eq!(d.s.store.disk_state(), DiskState::ReadOnly);
    assert!(d.s.store.at_rest());
    // In this boot the log is as true as it was: the blocks are found.
    d.io.set_disk_faults(DiskFaults::NONE);
    assert_eq!(found(d, v), [0, 1, 2, 3]);
}

#[test]
fn each_step_of_a_stop_that_fails_leaves_a_log_that_is_true() {
    let before = start_ops();
    let (mut saved, mut failed) = (0, 0);
    // Each operation of a stop, failed in turn: the writes of the four
    // blocks, the appends, the syncs, the directories, the mark.
    for failing in 1..64 {
        let (mut d, v) = warm();
        d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
        d.io.place_disk_fault(before + failing, PlacedFault::Fail);
        assert_eq!(d.save(), Ok(()));
        d.settle();
        let events = d.take();
        assert!(d.s.store.at_rest(), "operation {failing}");
        if d.io.disk_fault_counters().placed_fail() == 0 {
            // Past the stop's last operation: none of it failed.
            assert_eq!(events, [StoreEvent::Saved { blocks: 4 }]);
            assert!(failing > 20, "a stop of {failing} operations");
            break;
        }
        match events[..] {
            // A block whose write failed is dropped, and the stop goes on.
            [StoreEvent::Saved { blocks: 4 }] => saved += 1,
            [StoreEvent::DiskReadOnly { .. }] => failed += 1,
            ref other => panic!("operation {failing}: {other:?}"),
        }
        // Whatever the next start finds reads back as itself.
        let blocks = found(d, v);
        assert!(blocks.len() <= 4, "operation {failing}: {blocks:?}");
    }
    assert!(saved >= 4 && failed >= 8, "{saved} saved, {failed} failed");
}

#[test]
fn a_kill_at_any_point_of_a_stop_leaves_a_log_that_is_true() {
    let (mut whole, _) = warm();
    whole.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
    whole.ticks = 1_000;
    assert_eq!(whole.save(), Ok(()));
    whole.settle();
    let ticks = 1_000 - whole.ticks;
    assert!(ticks > 12, "{ticks} ticks to stop");
    let mut all = 0;
    for kill in 0..=ticks {
        let (mut d, v) = warm();
        d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
        d.ticks = kill;
        assert_eq!(d.save(), Ok(()));
        d.settle();
        // What was written and said to the log is found, each as itself.
        let blocks = found(d, v);
        all += blocks.len();
        if kill == ticks {
            assert_eq!(blocks, [0, 1, 2, 3]);
        }
    }
    assert!(all > 2 * ticks, "{all} blocks over {ticks} kills");
}

#[test]
fn a_stop_leaves_its_files_and_their_names_on_the_drives() {
    // A power loss, and a start that is told it is the same boot, so
    // that it takes the log back if it finds it whole: after a planned
    // stop it does, every block; without one, the files' names are gone,
    // and what was written and not synced with them.
    for stopped in [true, false] {
        let (mut d, v) = warm();
        d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
        if stopped {
            assert_eq!(d.save(), Ok(()));
            d.settle();
            assert_eq!(d.take(), [StoreEvent::Saved { blocks: 4 }]);
        } else {
            for block in 0..4 {
                d.demote(v, block);
            }
            assert_eq!(d.s.store.disk_blocks(), 4);
        }
        let boot = d.boot;
        let mut next = d.rebooted(sizes(), Scripted::default());
        next.boot = boot;
        next.open();
        let kept = cached(&mut next, v);
        let all: &[u32] = if stopped { &[0, 1, 2, 3] } else { &[] };
        assert_eq!(kept, all, "stopped: {stopped}");
    }
}
