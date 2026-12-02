// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A disk tier that keeps a log: what it wrote is found by the store that
//! starts after the process has ended, in the same boot, on the same
//! files; and by no other.

use crate::deck::{self, Deck};
use crate::scripted::Scripted;
use crate::shelf::{self, BLOCK};
use longshore_common::io::extents::Extent;
use longshore_s3_cache::store::{DiskState, StoreError, StoreSizes, Version};

pub const WHOLE: usize = BLOCK as usize;

/// Four chunks in memory, eight on two drives, and a log.
pub fn sizes() -> StoreSizes {
    deck::sizes(4, 8, (8, 2)).with_log()
}

/// A deck of [`sizes`] with the test's policy, its tier ready.
pub fn deck() -> Deck<Scripted> {
    Deck::ready(sizes(), Scripted::default())
}

/// The process killed, and the store started again on the same files:
/// the deck of that start, its tier ready.
pub fn restarted(d: Deck<Scripted>) -> Deck<Scripted> {
    let mut next = d.killed(sizes(), Scripted::default());
    next.open();
    next
}

/// The version the store knows `key` at.
pub fn version(d: &Deck<Scripted>, key: &str) -> Option<Version> {
    d.s.store
        .known(shelf::path(key))
        .map(|known| known.version())
}

#[test]
fn a_tier_with_a_log_starts_cold_on_new_files_and_learns_nothing_before() {
    let mut d = Deck::closed(sizes(), Scripted::default(), 1);
    assert_eq!(d.s.learn("a", "e", 1), Err(StoreError::NotReady), "closed");
    d.start_open().unwrap();
    assert_eq!(d.s.learn("a", "e", 1), Err(StoreError::NotReady), "opening");
    assert_eq!(d.s.x.free_count(), 4, "two chunks are the log's");
    d.settle();
    assert_eq!(d.s.store.disk_state(), DiskState::Ready);
    assert_eq!((d.s.store.disk_blocks(), d.s.store.paths()), (0, 0));
    assert!(d.s.learn("a", "e", 1).is_ok());
}

#[test]
fn what_went_to_disk_is_found_by_the_store_that_starts_after_a_kill() {
    let mut d = deck();
    let v = d.s.learn("a", "etag-a", 3).unwrap();
    let w = d.s.learn("b", "etag-b", 2).unwrap();
    for block in 0..3 {
        let _: Extent = d.keep("a", v, block);
        d.demote(v, block);
    }
    // And one block of another object that stays in memory.
    let _: Extent = d.keep("b", w, 0);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (1, 3));

    let mut d = restarted(d);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 3));
    // The object is known as it was, at a version of this start's own.
    let known = d.s.store.known(shelf::path("a")).unwrap();
    assert_eq!(
        (known.etag(), known.size()),
        (&b"etag-a"[..], 3 * u64::from(BLOCK))
    );
    assert_eq!(known.confirmed_ns(), 0, "not confirmed since the start");
    let again = known.version();
    assert_eq!(version(&d, "b"), None, "what was in memory alone is gone");
    assert_eq!(d.s.store.paths(), 1);
    for block in 0..3 {
        let (chunk, ok) = d.read_back(again, block);
        assert!(ok && d.holds(chunk, v, block, WHOLE), "block {block}");
        assert!(d.s.release(chunk));
    }
}

/// A deck whose tier keeps three blocks of `a` on disk; the version they
/// were written at.
pub fn kept() -> (Deck<Scripted>, Version) {
    let mut d = deck();
    let v = d.s.learn("a", "etag-a", 3).unwrap();
    for block in 0..3 {
        let _: Extent = d.keep("a", v, block);
        d.demote(v, block);
    }
    assert_eq!(d.s.store.disk_blocks(), 3);
    (d, v)
}

/// What the store holds: paths, blocks on disk.
pub fn holds(d: &Deck<Scripted>) -> (usize, usize) {
    (d.s.store.paths(), d.s.store.disk_blocks())
}

#[test]
fn a_log_of_another_boot_is_not_taken_back() {
    // The same files, whole, and a machine that was started again since:
    // what the drives hold is not known to be what was written.
    let (d, _) = kept();
    let mut next = d.killed(sizes(), Scripted::default());
    next.boot = [0xb1; 16];
    next.open();
    assert_eq!(holds(&next), (0, 0));
    // And the start after that one, in its boot, finds its own log.
    let v = next.s.learn("a", "etag-2", 1).unwrap();
    let _: Extent = next.keep("a", v, 0);
    next.demote(v, 0);
    let boot = next.boot;
    let mut third = next.killed(sizes(), Scripted::default());
    third.boot = boot;
    third.open();
    assert_eq!(holds(&third), (1, 1));
}

#[test]
fn a_power_loss_starts_the_tier_cold() {
    let (mut d, _) = kept();
    d.io.power_loss();
    let mut next = Deck::on(
        d.io,
        crate::shelf::Shelf::of(sizes(), Scripted::default()),
        2,
    );
    next.boot = [0xb1; 16];
    next.open();
    assert_eq!(holds(&next), (0, 0));
}

#[test]
fn a_log_is_taken_back_only_for_a_tier_of_its_shape() {
    let other = [
        deck::sizes(4, 8, (6, 2)).with_log(),
        deck::sizes(4, 8, (8, 1)).with_log(),
    ];
    for sizes in other {
        let (d, _) = kept();
        let mut next = d.killed(sizes, Scripted::default());
        next.open();
        assert_eq!(holds(&next), (0, 0), "{sizes:?}");
    }
    // More memory, or more paths, is the same tier.
    let (d, _) = kept();
    let mut next = d.killed(deck::sizes(6, 16, (8, 2)).with_log(), Scripted::default());
    next.open();
    assert_eq!(holds(&next), (1, 3));
}

#[test]
fn a_log_is_taken_back_only_for_the_files_it_was_written_for() {
    // The cache files in another order.
    let (d, _) = kept();
    let mut swapped = d.killed(sizes(), Scripted::default());
    swapped.names.reverse();
    swapped.open();
    assert_eq!(holds(&swapped), (0, 0));

    // A start with another log claims the files: the first log, which
    // still names them, is of the files as they were.
    let (first, _) = kept();
    let mut other = first.killed(sizes(), Scripted::default());
    other.log = "other.log".to_string();
    other.open();
    assert_eq!(holds(&other), (0, 0), "its log is new");
    let w = other.s.learn("b", "etag-b", 1).unwrap();
    let _: Extent = other.keep("b", w, 0);
    other.demote(w, 0);
    let mut back = other.killed(sizes(), Scripted::default());
    back.open();
    assert_eq!(holds(&back), (0, 0), "the files are another start's now");
}

#[test]
fn a_log_with_a_bit_changed_is_not_believed() {
    let (whole, _) = kept();
    let len = whole.s.store.log_bytes();
    assert!(len > 64 + 3 * 21, "{len} bytes of log");
    // A bit of the header, of the first record's head, of its entries,
    // and of the last byte of the log.
    for at in [0, 30, 63, 64, 67, 68, 71, 72, 100, len - 1] {
        let (mut d, v) = kept();
        d.io.process_exit();
        d.io.corrupt_medium_bit(deck::LOG, at, 2).unwrap();
        let mut next = d.killed(sizes(), Scripted::default());
        next.open();
        // Nothing, or what the log said before the bit: never a block
        // that is not its own.
        let blocks = next.s.store.disk_blocks();
        assert!(blocks < 3, "byte {at}: {blocks} blocks");
        if let Some(again) = version(&next, "a") {
            for block in 0..3 {
                if let Ok(chunk) = next.read(again, block) {
                    next.settle();
                    assert!(next.holds(chunk, v, block, WHOLE), "byte {at}");
                }
            }
        }
    }
}

#[test]
fn a_log_cut_in_its_last_record_is_taken_back_up_to_there() {
    // What a kill in the middle of an append leaves: the head of a
    // record and some of its bytes.
    let (mut d, v) = kept();
    let len = d.s.store.log_bytes();
    d.io.process_exit();
    let mut cut = vec![200, 0, 0, 0, 1, 2, 3, 4];
    cut.extend_from_slice(&[0xaa; 50]);
    d.scribble(deck::LOG, len, &cut);
    let mut next = d.killed(sizes(), Scripted::default());
    next.open();
    assert_eq!(holds(&next), (1, 3));
    let again = version(&next, "a").unwrap();
    let (chunk, ok) = next.read_back(again, 2);
    assert!(ok && next.holds(chunk, v, 2, WHOLE));
}

#[test]
fn a_whole_record_that_does_not_check_starts_the_tier_cold() {
    // A record all there with entries that are not what its checksum
    // says: whatever is behind it may free what is before it.
    let (mut d, _) = kept();
    let len = d.s.store.log_bytes();
    d.io.process_exit();
    let mut bad = vec![5, 0, 0, 0, 1, 2, 3, 4];
    bad.extend_from_slice(&[3, 0, 0, 0, 0]);
    d.scribble(deck::LOG, len, &bad);
    let mut next = d.killed(sizes(), Scripted::default());
    next.open();
    assert_eq!(holds(&next), (0, 0));
}

#[test]
fn a_chunk_the_log_names_is_not_written_again_before_the_log_frees_it() {
    let (mut d, v) = kept();
    let w = d.s.learn("b", "etag-b", 2).unwrap();
    let first = d.keep("b", w, 0);
    let _: Vec<crate::scripted::Told> = d.s.store.policy_mut().take();
    // The object goes, and its three chunks with it; a victim sent to
    // disk in the same turn is written into none of them.
    assert!(d.s.forget("a"));
    assert_eq!(d.s.store.disk_blocks(), 0);
    d.s.store.policy_mut().next = vec![d.s.number(first)];
    let mut spare = Vec::new();
    while let Some(taken) = d.s.take() {
        spare.push(taken);
    }
    d.settle();
    let told = d.s.store.policy_mut().take();
    assert!(
        told.contains(&crate::scripted::Told::DiskAdmit(3)),
        "{told:?}"
    );
    // The log appended, the three are free again.
    for taken in spare {
        assert!(d.s.release(taken));
    }
    let _: Extent = d.keep("b", w, 1);
    d.demote(w, 1);
    let after = d.s.store.policy_mut().take();
    assert!(
        after.contains(&crate::scripted::Told::DiskAdmit(0)),
        "{after:?}"
    );
    assert_eq!(d.read(v, 0), Err(StoreError::NotOnDisk));
}
