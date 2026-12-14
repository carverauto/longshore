// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A start of a disk tier that keeps a log, where it can go wrong: a step
//! of it that fails, a kill in the middle of it, a log it cannot append
//! to, a log longer than it reads at once, and files it is not given as
//! it was planned.

use crate::deck::{self, Deck};
use crate::logging::{holds, kept, restarted, sizes, version, WHOLE};
use crate::scripted::Scripted;
use crate::shelf::BLOCK;
use longshore_common::io::extents::Extent;
use longshore_s3_cache::store::{DiskState, StoreError};

#[test]
fn a_step_of_the_start_that_fails_turns_the_tier_off_and_an_append_makes_it_read_only() {
    use longshore_common::sim::PlacedFault;
    use longshore_s3_cache::store::{FileError, StoreEvent};
    let (mut off, mut read_only) = (0, 0);
    // Each operation of a start and of two blocks sent to disk, failed
    // in turn.
    for failing in 1..=20 {
        let mut d = Deck::closed(sizes(), Scripted::default(), 1);
        d.io.place_disk_fault(failing, PlacedFault::Fail);
        d.start_open().unwrap();
        d.settle();
        if d.s.store.disk_state() == DiskState::Off {
            // The tier is off, with every file closed, the log's too.
            assert_eq!(d.s.store.disk_files(), 0, "operation {failing}");
            assert!(matches!(d.take()[..], [StoreEvent::DiskOff { .. }]));
            off += 1;
            continue;
        }
        assert_eq!(d.take(), [StoreEvent::DiskReady], "operation {failing}");
        let v = d.s.learn("a", "etag-a", 3).unwrap();
        for block in 0..2 {
            let _: Extent = d.keep("a", v, block);
            d.demote(v, block);
        }
        if d.s.store.disk_state() != DiskState::ReadOnly {
            continue;
        }
        read_only += 1;
        let why = FileError::Io { errno: 5 };
        assert_eq!(d.take(), [StoreEvent::DiskReadOnly { why }]);
        // What it keeps it still gives back, and it takes no more.
        let before = d.s.store.disk_blocks();
        assert!(before > 0, "operation {failing}");
        let _: Extent = d.keep("a", v, 2);
        d.demote(v, 2);
        assert_eq!(d.s.store.disk_blocks(), before);
        assert_eq!(d.s.find(v, 2), None, "the victim was dropped");
        let (chunk, ok) = d.read_back(v, 0);
        assert!(ok && d.holds(chunk, v, 0, WHOLE));
        assert!(d.s.release(chunk));
        // What it drops from here the log is never told, and those
        // chunks are never written again: the tier is at rest all the
        // same.
        assert!(d.s.forget("a"));
        d.settle();
        assert!(d.s.store.at_rest(), "operation {failing}");
        assert_eq!(d.s.store.disk_blocks(), 0);
        // And the next start believes nothing the log did not say.
        let mut next = restarted(d);
        if let Some(again) = version(&next, "a") {
            for block in 0..3 {
                if let Ok(read) = next.read(again, block) {
                    next.settle();
                    assert!(next.holds(read, v, block, WHOLE), "operation {failing}");
                }
            }
        }
    }
    assert!(off >= 4, "{off} steps of the start turned the tier off");
    assert_eq!(read_only, 2, "an append for each block");
}

#[test]
fn a_tier_is_given_a_log_if_and_only_if_it_keeps_one() {
    use longshore_s3_cache::store::DiskFiles;
    let (boot, run) = ([1; 16], [2; 16]);
    let drives = [deck::path(0), deck::path(1)];
    let names: Vec<&str> = drives.iter().map(String::as_str).collect();
    let long = "x".repeat(4000);
    let refused = [
        (DiskFiles::new(&names), "no log for a tier that keeps one"),
        (
            DiskFiles::new(&names).with_log(&drives[1], boot, run),
            "a log that is one of the cache files",
        ),
        (DiskFiles::new(&names).with_log("", boot, run), "no name"),
        (
            DiskFiles::new(&names).with_log(&long, boot, run),
            "too long",
        ),
    ];
    let mut d = Deck::closed(sizes(), Scripted::default(), 1);
    for (files, why) in refused {
        let opened = d.s.store.open_disk(&mut d.io, &mut d.s.x, &files);
        assert_eq!(opened, Err(StoreError::Drives), "{why}");
        assert_eq!(d.s.store.disk_state(), DiskState::Closed);
        assert_eq!(d.s.x.free_count(), 7, "{why}: no chunk was taken");
    }
    // Three chunks are the log's: with two free there is no log.
    let held: Vec<Extent> = (0..5).map(|_| d.s.take().unwrap()).collect();
    let files = DiskFiles::new(&names).with_log(deck::LOG, boot, run);
    let full = d.s.store.open_disk(&mut d.io, &mut d.s.x, &files);
    assert_eq!(full, Err(StoreError::Full));
    assert!(d.s.release(held[0]));
    let fits = d.s.store.open_disk(&mut d.io, &mut d.s.x, &files);
    assert_eq!(fits, Ok(()));
    assert_eq!(d.s.x.free_count(), 0);

    // And a tier that keeps none is given none.
    let mut plain = Deck::closed(deck::sizes(4, 8, (8, 2)), Scripted::default(), 1);
    let given = plain
        .s
        .store
        .open_disk(&mut plain.io, &mut plain.s.x, &files);
    assert_eq!(given, Err(StoreError::Drives));
    assert_eq!(plain.s.store.log_bytes(), 0);
}

#[test]
fn a_start_whose_new_log_cannot_be_written_leaves_the_old_one_true() {
    use longshore_common::sim::PlacedFault;
    let (mut ready, mut off) = (0, 0);
    // Each operation of a start that takes a log back, failed in turn:
    // the backend counts from its first, and the first deck's own end at
    // the 21st; the second start's follow, up to the close of the log's
    // directory, and none of the third's is failed.
    for failing in 1..=38 {
        let (d, v) = kept();
        let mut second = d.killed(sizes(), Scripted::default());
        second.io.place_disk_fault(failing, PlacedFault::Fail);
        second.start_open().unwrap();
        second.settle();
        let held = holds(&second);
        match second.s.store.disk_state() {
            DiskState::Off => off += 1,
            DiskState::Ready => ready += 1,
            other @ (DiskState::None
            | DiskState::Closed
            | DiskState::Opening
            | DiskState::ReadOnly
            | DiskState::Stopped) => panic!("operation {failing}: {other:?}"),
        }
        // Whatever the second start came to, the third finds a log that
        // is whole: the first one's, or the second's.
        let mut third = restarted(second);
        let found = holds(&third);
        assert!(
            found == (1, 3) || found == held,
            "operation {failing}: {found:?} after {held:?}"
        );
        if let Some(again) = version(&third, "a") {
            for block in 0..3 {
                let (chunk, ok) = third.read_back(again, block);
                assert!(
                    ok && third.holds(chunk, v, block, WHOLE),
                    "operation {failing}"
                );
                assert!(third.s.release(chunk));
            }
        }
    }
    assert!(ready >= 4 && off >= 4, "{ready} ready, {off} off");
}

#[test]
fn a_kill_at_any_point_of_a_first_start_leaves_files_the_next_can_start_on() {
    let mut whole = Deck::closed(sizes(), Scripted::default(), 1);
    whole.open();
    let ticks = usize::MAX - whole.ticks;
    assert!(ticks > 6, "{ticks} ticks to start cold");
    for kill in 0..=ticks {
        let mut first = Deck::closed(sizes(), Scripted::default(), 1);
        first.ticks = kill;
        first.open();
        let mut d = restarted(first);
        assert_eq!(holds(&d), (0, 0), "killed after {kill} ticks");
        let v = d.s.learn("a", "etag-a", 1).unwrap();
        let _: Extent = d.keep("a", v, 0);
        d.demote(v, 0);
        let mut next = restarted(d);
        assert_eq!(holds(&next), (1, 1), "killed after {kill} ticks");
        let again = version(&next, "a").unwrap();
        let (chunk, ok) = next.read_back(again, 0);
        assert!(ok && next.holds(chunk, v, 0, WHOLE));
    }
}

#[test]
fn a_log_longer_than_a_block_is_taken_back_whole() {
    // Keys of a thousand bytes: each object named costs the log a
    // kilobyte, and eighty of them more than one of its buffers holds.
    let long = deck::sizes(4, 8, (8, 2)).with_key_max(1024).with_log();
    let key = |i: u32| format!("{i:0>1000}");
    let mut d = Deck::ready(long, Scripted::default());
    let mut last = Vec::new();
    for i in 0..80 {
        let v = d.s.learn(&key(i), "etag", 1).unwrap();
        let _: Extent = d.keep(&key(i), v, 0);
        d.demote(v, 0);
        last.push(v);
    }
    assert!(
        d.s.store.log_bytes() > u64::from(BLOCK),
        "a log of more than a block"
    );
    let kept = holds(&d);
    assert_eq!(kept.1, 8, "the tier is full");
    let mut next = d.killed(long, Scripted::default());
    next.open();
    assert_eq!(holds(&next), kept);
    // What is kept is of the last objects, each read back as itself.
    let mut found = 0;
    for i in 0..80 {
        let Some(again) = version(&next, &key(i)) else {
            continue;
        };
        let (chunk, ok) = next.read_back(again, 0);
        assert!(
            ok && next.holds(chunk, last[i as usize], 0, WHOLE),
            "object {i}"
        );
        assert!(next.s.release(chunk));
        found += 1;
    }
    assert_eq!(found, 8);
    // And its own log is short again: only what it keeps.
    assert!(next.s.store.log_bytes() < 16 << 10);
}
