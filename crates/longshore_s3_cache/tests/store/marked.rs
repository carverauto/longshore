// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The mark of a planned stop across starts: found after a reboot,
//! written over by the start that takes it back, and what a crash, a
//! kill, a power loss or a failed operation of that start leaves the
//! start after it.

use crate::deck;
use crate::restoring::{in_memory, stopped};
use crate::saving::{cached, sizes, warm};
use crate::scripted::Scripted;
use crate::shelf;
use longshore_common::io::extents::Extent;
use longshore_common::sim::PlacedFault;
use longshore_s3_cache::store::{DiskState, StoreEvent};

#[test]
fn a_planned_stop_is_found_after_a_reboot_and_a_kill_is_not() {
    for planned in [true, false] {
        let (mut d, v) = if planned {
            stopped()
        } else {
            let (mut d, v) = warm();
            for block in 0..4 {
                d.demote(v, block);
            }
            (d, v)
        };
        assert_eq!(d.s.store.disk_blocks(), 4);
        let _: Vec<StoreEvent> = d.take();
        let mut next = d.rebooted(sizes(), Scripted::default());
        next.open();
        let all: &[u32] = if planned { &[0, 1, 2, 3] } else { &[] };
        assert_eq!(cached(&mut next, v), all, "planned: {planned}");
    }
}

#[test]
fn a_crash_after_the_start_that_took_a_mark_back_starts_cold() {
    // The start after the stop takes the marked log back and writes over
    // the mark. A crash then, and the start after it has no mark to go
    // by: what it would find in the chunks is no longer known.
    let (d, v) = stopped();
    let mut second = d.rebooted(sizes(), Scripted::default());
    second.open();
    assert_eq!(cached(&mut second, v), [0, 1, 2, 3]);
    let mut third = second.rebooted(sizes(), Scripted::default());
    third.open();
    assert_eq!(cached(&mut third, v), [], "after a crash");
    assert_eq!(third.s.store.paths(), 0);
}

#[test]
fn a_kill_after_the_start_that_took_a_mark_back_finds_what_that_start_left() {
    // A kill is no crash: in the same boot the log is taken back as it
    // is, mark or no mark. It says what the second start said: three
    // blocks brought back to memory, which went with the process, and
    // one left on disk.
    let (d, v) = stopped();
    let mut second = d.rebooted(sizes(), Scripted::default());
    second.open();
    assert_eq!(in_memory(&mut second), [0, 2, 3]);
    let mut third = second.killed(sizes(), Scripted::default());
    third.open();
    assert_eq!(third.s.store.paths(), 1);
    assert_eq!(cached(&mut third, v), [1], "after a kill");
}

#[test]
fn a_power_loss_at_any_point_of_the_start_after_a_stop_serves_nothing_wrong() {
    let (first, _) = stopped();
    let mut whole = first.rebooted(sizes(), Scripted::default());
    whole.ticks = 1_000;
    whole.open();
    let ticks = 1_000 - whole.ticks;
    assert!(ticks > 12, "{ticks} ticks to start after a stop");
    let (mut all, mut none) = (0, 0);
    for lost in 0..=ticks {
        let (d, v) = stopped();
        let mut second = d.rebooted(sizes(), Scripted::default());
        second.ticks = lost;
        second.open();
        // Power is lost while the second start takes the log back; the
        // third finds the stop's blocks, each as itself, or none.
        let mut third = second.rebooted(sizes(), Scripted::default());
        third.open();
        match cached(&mut third, v).len() {
            4 => all += 1,
            0 => none += 1,
            some => panic!("lost after {lost} ticks: {some} blocks"),
        }
    }
    // Before the mark was written over, everything; after, nothing.
    assert!(all >= 4 && none >= 4, "{all} with all, {none} with none");
}

#[test]
fn a_start_that_takes_no_log_back_makes_the_files_its_own_for_good() {
    // The start after a stop cannot read the log: it starts cold, and
    // writes a block of its own. Power is lost. The log of the stop is
    // there again, whole and marked, and names files that are another
    // start's now.
    // Operations are numbered from the simulator's first: those of the
    // run that stopped are passed, and then come the start's.
    let (mut forced, mut failed) = (0, 0);
    for failing in 1..400 {
        let (d, v) = stopped();
        let mut second = d.rebooted(sizes(), Scripted::default());
        second.io.place_disk_fault(failing, PlacedFault::Fail);
        second.start_open().unwrap();
        second.settle();
        if second.io.disk_fault_counters().placed_fail() == 0 {
            if failed == 0 {
                continue;
            }
            break;
        }
        failed += 1;
        let ready = second.s.store.disk_state() == DiskState::Ready;
        if !ready || second.s.store.paths() != 0 {
            continue;
        }
        forced += 1;
        let _: Vec<StoreEvent> = second.take();
        let w = second.s.learn("b", "etag-b", 1).unwrap();
        let _: Extent = second.keep("b", w, 0);
        second.demote(w, 0);
        assert_eq!(second.s.store.disk_blocks(), 1);
        let mut third = second.rebooted(sizes(), Scripted::default());
        third.open();
        assert_eq!(cached(&mut third, v), [], "operation {failing}");
        assert_eq!(third.s.store.paths(), 0, "operation {failing}");
    }
    assert!(failed > 12, "{failed} operations of a start failed");
    assert!(forced >= 2, "{forced} starts that could not read the log");
}

#[test]
fn a_start_that_fails_comes_to_rest_and_leaves_the_stop_whole_or_nothing() {
    // Each operation of the start after a stop, failed in turn. A tier
    // that is off wrote no chunk: the start after it finds every block
    // the stop saved while the marked log is the one in place, and none
    // once a start's own log has taken its place, whatever the log was
    // still owed when the tier went off. Its own log takes that place
    // for good only with the sync of the directory, and a tier that went
    // off before that sync was done leaves the marked log after a reboot.
    let (mut failed, mut whole, mut cold, mut working) = (0, 0, 0, 0);
    for failing in 1..400 {
        let (d, v) = stopped();
        let mut second = d.rebooted(sizes(), Scripted::default());
        second.io.place_disk_fault(failing, PlacedFault::Fail);
        second.start_open().unwrap();
        second.settle();
        assert!(second.s.store.at_rest(), "operation {failing}");
        if second.io.disk_fault_counters().placed_fail() == 0 {
            if failed == 0 {
                continue;
            }
            break;
        }
        failed += 1;
        let events = second.take();
        // An append that failed once the tier was ready: it takes no
        // more, as when any append fails.
        if second.s.store.disk_state() == DiskState::ReadOnly {
            continue;
        }
        if second.s.store.disk_state() != DiskState::Off {
            // A tier that is ready is ready for good: it takes a block,
            // and its log hears of it.
            assert_eq!(events, [StoreEvent::DiskReady], "operation {failing}");
            let (said, w) = (
                second.s.store.log_bytes(),
                second.s.learn("b", "etag-b", 1).unwrap(),
            );
            let _: Extent = second.keep("b", w, 0);
            second.demote(w, 0);
            assert!(second.s.store.at_rest() && second.s.store.log_bytes() > said);
            working += 1;
            continue;
        }
        // And one that is off stays off, with one event to say so.
        assert!(
            matches!(events[..], [StoreEvent::DiskOff { .. }]),
            "{events:?}"
        );
        second.poll();
        second.settle();
        assert_eq!(second.s.store.disk_state(), DiskState::Off);
        assert!(second.take().is_empty(), "operation {failing}");
        let mut third = second.rebooted(sizes(), Scripted::default());
        third.open();
        match cached(&mut third, v).len() {
            4 => whole += 1,
            0 => cold += 1,
            some => panic!("operation {failing}: {some} blocks"),
        }
    }
    assert!(whole >= 4, "{whole} whole, {cold} cold");
    assert!(working >= 4, "{working} starts that went on");
}

#[test]
fn a_start_that_fails_in_the_boot_of_the_stop_leaves_the_old_log_in_its_place() {
    // Within one boot a log is taken back mark or no mark. A start whose
    // tier goes off, wherever it had come to, leaves the log it found:
    // its own, unfinished, is not put in that one's place, and the start
    // after it has every block.
    let (mut failed, mut off) = (0, 0);
    for failing in 1..400 {
        let (d, v) = stopped();
        let mut second = d.killed(sizes(), Scripted::default());
        second.io.place_disk_fault(failing, PlacedFault::Fail);
        second.start_open().unwrap();
        second.settle();
        if second.io.disk_fault_counters().placed_fail() == 0 {
            if failed == 0 {
                continue;
            }
            break;
        }
        failed += 1;
        if second.s.store.disk_state() != DiskState::Off {
            continue;
        }
        off += 1;
        let mut third = second.killed(sizes(), Scripted::default());
        third.open();
        assert_eq!(cached(&mut third, v), [0, 1, 2, 3], "operation {failing}");
    }
    assert!(off >= 8, "{off} starts whose tier went off");
}

#[test]
fn a_log_of_a_format_this_build_does_not_read_is_not_guessed_at() {
    let (mut d, v) = stopped();
    d.io.process_exit();
    // The header of the log as a later build might write it: the same
    // but for its format, and with a checksum that is right.
    let mut header = Vec::new();
    header.extend_from_slice(b"lngshrL\x01");
    header.extend_from_slice(&3u32.to_le_bytes());
    for field in [shelf::BLOCK, deck::HEAD, 8, 2] {
        header.extend_from_slice(&field.to_le_bytes());
    }
    header.extend_from_slice(&d.boot);
    header.extend_from_slice(&d.run);
    let crc = longshore_crc::crc32c(&header);
    header.extend_from_slice(&crc.to_le_bytes());
    assert_eq!(header.len(), 64);
    d.scribble(deck::LOG, 0, &header);
    let mut next = d.killed(sizes(), Scripted::default());
    next.open();
    assert_eq!(cached(&mut next, v), []);
    // With its own format in that place the log is read: the test's
    // header is the one the store writes.
    let (mut same, w) = stopped();
    same.io.process_exit();
    header[8..12].copy_from_slice(&2u32.to_le_bytes());
    let fixed = longshore_crc::crc32c(&header[..60]);
    header[60..].copy_from_slice(&fixed.to_le_bytes());
    same.scribble(deck::LOG, 0, &header);
    let mut read = same.killed(sizes(), Scripted::default());
    read.open();
    assert_eq!(cached(&mut read, w), [0, 1, 2, 3]);
}
