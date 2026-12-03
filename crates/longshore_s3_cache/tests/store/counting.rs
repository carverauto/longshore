// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a store counts: each count rises by one for the thing it is of,
//! and for nothing else.

use crate::deck::{self, Deck};
use crate::scripted::Scripted;
use crate::shelf::Shelf;
use longshore_common::io::extents::Extent;
use longshore_common::sim::{DiskFaults, PlacedFault};
use longshore_s3_cache::store::{StoreCounts, StoreError};

/// Every count, in the order they are declared, with its name.
fn all(c: StoreCounts) -> [(&'static str, u64); 22] {
    [
        ("memory_hits", c.memory_hits()),
        ("kept", c.kept()),
        ("uncached", c.uncached()),
        ("dropped", c.dropped()),
        ("demoted", c.demoted()),
        ("demote_failed", c.demote_failed()),
        ("disk_reads", c.disk_reads()),
        ("disk_hits", c.disk_hits()),
        ("disk_read_failed", c.disk_read_failed()),
        ("disk_corrupt", c.disk_corrupt()),
        ("disk_read_lost", c.disk_read_lost()),
        ("promoted", c.promoted()),
        ("disk_dropped", c.disk_dropped()),
        ("invalidated", c.invalidated()),
        ("versions", c.versions()),
        ("paths_given_up", c.paths_given_up()),
        ("restored", c.restored()),
        ("log_appends", c.log_appends()),
        ("saved", c.saved()),
        ("reloaded", c.reloaded()),
        ("log_rewrites", c.log_rewrites()),
        ("log_rewrites_failed", c.log_rewrites_failed()),
    ]
}

/// The counts that rose since `before`, each with by how much.
fn rose(before: StoreCounts, now: StoreCounts) -> Vec<(&'static str, u64)> {
    let (was, is) = (all(before), all(now));
    let pairs = was.iter().zip(is.iter());
    pairs
        .filter(|(a, b)| a.1 != b.1)
        .map(|(a, b)| (a.0, b.1 - a.1))
        .collect()
}

/// What `act` made the deck's store count.
fn counted(
    d: &mut Deck<Scripted>,
    act: impl FnOnce(&mut Deck<Scripted>),
) -> Vec<(&'static str, u64)> {
    let before = d.s.store.counts();
    act(d);
    rose(before, d.s.store.counts())
}

/// A deck of four chunks in memory and four on one drive, its tier
/// ready. Sending a block to disk with [`Deck::demote`] reads it once,
/// to find its chunk, and takes chunks until there is none: a hit in
/// memory and a chunk not to be had are counted each time.
fn deck() -> Deck<Scripted> {
    Deck::ready(deck::sizes(4, 3, (4, 1)), Scripted::default())
}

#[test]
fn a_store_that_did_nothing_counted_nothing() {
    let d = deck();
    assert_eq!(d.s.store.counts(), StoreCounts::default());
    assert!(all(d.s.store.counts()).iter().all(|(_, n)| *n == 0));
}

#[test]
fn versions_blocks_kept_and_hits_in_memory_are_counted() {
    let mut d = deck();
    let learned = counted(&mut d, |d| {
        let v = d.s.learn("a", "e", 2).unwrap();
        assert_eq!(d.s.learn("a", "e", 2), Ok(v), "confirmed, not named anew");
        assert!(d.s.learn("a", "e2", 2).is_ok());
        assert!(d.s.learn("", "e", 1).is_err());
    });
    // The change found nothing cached to drop.
    assert_eq!(learned, [("versions", 2)]);
    let v = d.s.learn("b", "e", 2).unwrap();
    let kept = counted(&mut d, |d| {
        let chunk = d.keep("b", v, 0);
        assert_eq!(d.s.insert("b", v, 0, chunk), Err(StoreError::Present));
    });
    assert_eq!(kept, [("kept", 1)]);
    let read = counted(&mut d, |d| {
        assert!(d.s.has(v, 0) && d.s.has(v, 0));
        assert_eq!(d.s.find(v, 1), None, "a miss is the cache's to count");
    });
    assert_eq!(read, [("memory_hits", 2)]);
}

#[test]
fn blocks_that_go_with_their_object_are_counted_in_either_tier() {
    let mut d = deck();
    let v = d.s.learn("a", "e", 3).unwrap();
    for block in 0..3 {
        let _: Extent = d.keep("a", v, block);
    }
    d.demote(v, 0);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (2, 1));
    let changed = counted(&mut d, |d| assert!(d.s.learn("a", "e2", 3).is_ok()));
    assert_eq!(changed, [("invalidated", 3), ("versions", 1)]);
    let w = d.s.learn("b", "e", 1).unwrap();
    let _: Extent = d.keep("b", w, 0);
    let forgotten = counted(&mut d, |d| {
        assert!(d.s.forget("b"));
        assert!(!d.s.forget("b"));
    });
    assert_eq!(forgotten, [("invalidated", 1)]);
}

#[test]
fn a_path_given_up_for_another_is_counted_with_its_blocks() {
    let mut d = deck();
    let v = d.s.learn("a", "e", 1).unwrap();
    let _: Extent = d.keep("a", v, 0);
    d.demote(v, 0);
    d.s.know("b", "e", 1);
    d.s.know("c", "e", 1);
    // The table of three is full: the next path takes the place of `a`,
    // whose one block is on disk.
    let given = counted(&mut d, |d| d.s.know("d", "e", 1));
    assert_eq!(
        given,
        [("invalidated", 1), ("versions", 1), ("paths_given_up", 1)]
    );
}

#[test]
fn victims_are_counted_by_what_became_of_them() {
    let mut d = deck();
    let v = d.s.learn("a", "e", 3).unwrap();
    let chunks: Vec<u32> = (0..3)
        .map(|block| {
            let chunk = d.keep("a", v, block);
            d.s.number(chunk)
        })
        .collect();
    // One dropped as the policy says, one sent to disk and written.
    let dropped = counted(&mut d, |d| {
        d.s.store.policy_mut().drop = true;
        d.s.store.policy_mut().next = vec![chunks[0]];
        let taken = d.s.take().unwrap();
        d.s.store.policy_mut().drop = false;
        assert!(d.s.release(taken));
    });
    assert_eq!(dropped, [("dropped", 1)]);
    let written = counted(&mut d, |d| d.demote(v, 1));
    assert_eq!(
        written,
        [("memory_hits", 1), ("uncached", 1), ("demoted", 1)]
    );
    // One whose write fails: the tier's fourth operation.
    d.io.place_disk_fault(4, PlacedFault::Fail);
    let failed = counted(&mut d, |d| d.demote(v, 2));
    assert_eq!(
        failed,
        [("memory_hits", 1), ("uncached", 1), ("demote_failed", 1)]
    );
}

#[test]
fn a_victim_that_cannot_go_to_disk_is_counted_as_dropped() {
    // The tier's files never opened: sent to disk, dropped at once.
    let mut closed = Deck::closed(deck::sizes(2, 3, (4, 1)), Scripted::default(), 1);
    let v = closed.s.learn("a", "e", 2).unwrap();
    let first = closed.keep("a", v, 0);
    let _: Extent = closed.keep("a", v, 1);
    let unready = counted(&mut closed, |d| {
        d.s.store.policy_mut().next = vec![d.s.number(first)];
        assert!(d.s.take().is_some());
    });
    assert_eq!(unready, [("dropped", 1)]);

    // A disk tier that is full, and a policy that gives nothing up.
    let mut d = Deck::ready(deck::sizes(4, 3, (1, 1)), Scripted::default());
    let w = d.s.learn("a", "e", 2).unwrap();
    let _: Extent = d.keep("a", w, 0);
    d.demote(w, 0);
    let _: Extent = d.keep("a", w, 1);
    let full = counted(&mut d, |d| d.demote(w, 1));
    assert_eq!(full, [("memory_hits", 1), ("uncached", 1), ("dropped", 1)]);
    // And one that gives its block up for the next.
    let _: Extent = d.keep("a", w, 1);
    let gave = counted(&mut d, |d| {
        d.s.store.policy_mut().disk_next = vec![0];
        d.demote(w, 1);
    });
    assert_eq!(
        gave,
        [
            ("memory_hits", 1),
            ("uncached", 1),
            ("demoted", 1),
            ("disk_dropped", 1)
        ]
    );
}

#[test]
fn no_chunk_to_be_had_is_counted() {
    let mut s: Shelf = Shelf::new(2, 2);
    let held = [s.take().unwrap(), s.take().unwrap()];
    let before = s.store.counts();
    assert_eq!(s.take(), None);
    assert_eq!(rose(before, s.store.counts()), [("uncached", 1)]);
    assert!(s.release(held[0]) && s.release(held[1]));
}

/// A deck whose tier keeps block 0 of `a`, and nothing in memory.
fn on_disk() -> (Deck<Scripted>, longshore_s3_cache::store::Version) {
    let mut d = deck();
    let v = d.s.learn("a", "e", 2).unwrap();
    let _: Extent = d.keep("a", v, 0);
    d.demote(v, 0);
    (d, v)
}

#[test]
fn a_read_from_disk_is_counted_once_and_by_how_it_ended() {
    // Well, and left on disk; then well, and moved to memory.
    let (mut d, v) = on_disk();
    let stayed = counted(&mut d, |d| {
        let chunk = d.read(v, 0).unwrap();
        assert_eq!(d.read(v, 0), Ok(chunk), "joined, not read again");
        d.settle();
        assert!(!d.s.release(chunk) && d.s.release(chunk));
    });
    assert_eq!(stayed, [("disk_reads", 1), ("disk_hits", 1)]);
    let moved = counted(&mut d, |d| {
        d.s.store.policy_mut().promote = true;
        let (_, ok) = d.read_back(v, 0);
        assert!(ok);
    });
    assert_eq!(
        moved,
        [("disk_reads", 1), ("disk_hits", 1), ("promoted", 1)]
    );
    assert_eq!(d.read(v, 1), Err(StoreError::NotOnDisk));
    assert_eq!(d.s.store.counts().disk_reads(), 2, "a refusal is no read");
}

#[test]
fn a_read_from_disk_that_fails_is_counted_as_failed() {
    let (mut d, v) = on_disk();
    d.io.set_disk_faults(DiskFaults::NONE.with_read_error(1_000_000));
    let failed = counted(&mut d, |d| assert!(!d.read_back(v, 0).1));
    assert_eq!(failed, [("disk_reads", 1), ("disk_read_failed", 1)]);
}

#[test]
fn a_read_from_disk_of_bytes_that_were_not_written_is_counted_as_corrupt() {
    let (mut d, v) = on_disk();
    d.io.set_disk_faults(DiskFaults::NONE.with_bit_flip(1_000_000));
    let corrupt = counted(&mut d, |d| assert!(!d.read_back(v, 0).1));
    assert_eq!(corrupt, [("disk_reads", 1), ("disk_corrupt", 1)]);
}

#[test]
fn a_read_from_disk_whose_block_goes_meanwhile_is_counted_as_lost() {
    let (mut d, v) = on_disk();
    let lost = counted(&mut d, |d| {
        let chunk = d.read(v, 0).unwrap();
        assert!(d.s.forget("a"));
        d.settle();
        assert!(d.s.release(chunk));
    });
    assert_eq!(
        lost,
        [("disk_reads", 1), ("disk_read_lost", 1), ("invalidated", 1)]
    );
}

#[test]
fn a_read_from_disk_with_no_chunk_to_read_into_is_no_read() {
    let (mut d, v) = on_disk();
    let none = counted(&mut d, |d| {
        let held: Vec<Extent> = (0..4).map(|_| d.s.take().unwrap()).collect();
        assert_eq!(d.read(v, 0), Err(StoreError::Full));
        for chunk in held {
            assert!(d.s.release(chunk));
        }
    });
    assert_eq!(none, [("uncached", 1)]);
}

#[test]
fn appends_to_the_log_and_blocks_taken_back_are_counted() {
    let sizes = deck::sizes(4, 3, (4, 1)).with_log();
    let mut d = Deck::ready(sizes, Scripted::default());
    assert_eq!(
        d.s.store.counts().log_appends(),
        0,
        "an empty log says nothing"
    );
    let v = d.s.learn("a", "e", 3).unwrap();
    let said = counted(&mut d, |d| {
        for block in 0..2 {
            let _: Extent = d.keep("a", v, block);
            d.demote(v, block);
        }
    });
    assert_eq!(
        said,
        [
            ("memory_hits", 2),
            ("kept", 2),
            ("uncached", 2),
            ("demoted", 2),
            ("log_appends", 2)
        ]
    );
    let mut next = d.killed(sizes, Scripted::default());
    next.open();
    let counts = next.s.store.counts();
    // Two blocks taken back, and said again in one record of the new log.
    assert_eq!(
        rose(StoreCounts::default(), counts),
        [("restored", 2), ("log_appends", 1)]
    );
}

#[test]
fn counts_go_to_another_thread_as_numbers_and_come_back_the_same() {
    // Each number is its own count, in the order the counts are declared.
    let distinct: [u64; StoreCounts::LEN] = core::array::from_fn(|i| i as u64 + 1);
    let counts = StoreCounts::from_numbers(&distinct);
    assert_eq!(counts.numbers(), distinct);
    assert_eq!(all(counts).map(|(_, n)| n), distinct);
    assert_eq!(
        StoreCounts::from_numbers(&[0; StoreCounts::LEN]),
        StoreCounts::default()
    );
    // What a store counted, posted on a board and read from it.
    let (mut d, v) = on_disk();
    assert!(d.read_back(v, 0).1);
    let counted = d.s.store.counts();
    let (mut post, view) = longshore_s3_cache::board::board::<{ StoreCounts::LEN }>();
    post.post(&counted.numbers());
    assert_eq!(StoreCounts::from_numbers(&view.read()), counted);
    assert_eq!(
        view.read()[6..8],
        [1, 1],
        "one read of the disk, and its hit"
    );
}
