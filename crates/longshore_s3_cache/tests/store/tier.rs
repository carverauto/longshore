// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The memory tier: blocks kept in chunks, found and held, and evicted to
//! make room.

use crate::shelf::{Shelf, AHEAD};
use longshore_common::io::extents::{Extent, Extents};
use longshore_s3_cache::store::{Path, StoreError, BLOCKS_MOST};

#[test]
fn a_block_fetched_into_a_chunk_is_found_in_that_chunk() {
    let mut s = Shelf::new(4, 2);
    let v = s.learn("a", "e", 3).unwrap();
    let chunk = s.take().unwrap();
    assert_eq!(s.x.holds(chunk), Some(1), "the fill's hold");
    assert_eq!(s.insert("a", v, 2, chunk), Ok(()));
    assert_eq!(s.x.holds(chunk), Some(2), "and the store's");
    assert!(!s.release(chunk), "kept: not free");
    assert_eq!(s.store.memory_blocks(), 1);
    let found = s.find(v, 2).unwrap();
    assert_eq!(found, chunk);
    assert_eq!(s.x.holds(chunk), Some(2), "the store's and the reader's");
    assert!(!s.release(found));
    assert!(
        s.find(v, 0).is_none() && s.find(v, 1).is_none(),
        "the others are not cached"
    );
}

#[test]
fn a_block_is_kept_only_for_its_paths_current_version() {
    let mut s = Shelf::new(4, 2);
    let v = s.learn("a", "e", 2).unwrap();
    let w = s.learn("b", "e", 2).unwrap();
    let chunk = s.take().unwrap();
    for (key, version, block, why) in [
        ("b", v, 0, StoreError::Stale),
        ("never", v, 0, StoreError::Stale),
        ("a", w, 0, StoreError::Stale),
        ("a", v, 2, StoreError::NoSuchBlock),
        ("a", v, u32::MAX, StoreError::NoSuchBlock),
    ] {
        assert_eq!(
            s.insert(key, version, block, chunk),
            Err(why),
            "{key} {block}"
        );
        assert_eq!(s.x.holds(chunk), Some(1), "no hold taken for a refusal");
    }
    assert_eq!(s.insert("a", v, 1, chunk), Ok(()), "the last block is one");
    assert_eq!(s.store.memory_blocks(), 1);
    assert!(!s.release(chunk));
}

#[test]
fn a_block_is_kept_once() {
    let mut s = Shelf::new(4, 2);
    let v = s.learn("a", "e", 2).unwrap();
    let first = s.fill("a", v, 0).unwrap();
    // A second fetch of the same block, as a race makes: its chunk is not kept.
    let second = s.take().unwrap();
    assert_eq!(s.insert("a", v, 0, second), Err(StoreError::Present));
    assert!(s.release(second), "the loser's chunk is free again");
    let found = s.find(v, 0).unwrap();
    assert_eq!(found, first);
    assert!(!s.release(found));
}

#[test]
fn a_chunk_holds_one_block_and_must_be_live() {
    let mut s = Shelf::new(4, 2);
    let v = s.learn("a", "e", 3).unwrap();
    let chunk = s.fill("a", v, 0).unwrap();
    // It holds block 0: it cannot take block 1 as well.
    let held = s.find(v, 0).unwrap();
    assert_eq!(s.insert("a", v, 1, held), Err(StoreError::Chunk));
    assert!(!s.release(held));
    assert_eq!(chunk, held);
    // A chunk let go of is stale.
    let gone = s.take().unwrap();
    assert!(s.release(gone));
    assert_eq!(s.insert("a", v, 1, gone), Err(StoreError::Chunk));
    assert_eq!(s.store.memory_blocks(), 1);
}

#[test]
fn a_full_tier_evicts_the_block_longest_unread() {
    let mut s = Shelf::new(4, 2);
    let v = s.learn("a", "e", 8).unwrap();
    for block in 0..4 {
        s.keep("a", v, block);
    }
    assert_eq!(s.x.free_count(), 0);
    // Block 0 was read since: it is spared, and block 1 goes.
    assert!(s.has(v, 0));
    s.keep("a", v, 4);
    assert!(s.has(v, 0) && !s.has(v, 1), "the oldest unread went");
    assert!(s.has(v, 2) && s.has(v, 3) && s.has(v, 4));
    assert_eq!(s.store.memory_blocks(), 4);
}

#[test]
fn an_eviction_takes_a_sixteenth_of_the_tier_and_eight_at_most() {
    for (memory, batch) in [
        (1, 1),
        (15, 1),
        (16, 1),
        (31, 1),
        (32, 2),
        (128, 8),
        (160, 8),
    ] {
        let mut s = Shelf::new(memory, 1);
        let v = s.learn("a", "e", u64::from(memory) + 1).unwrap();
        for block in 0..memory {
            s.keep("a", v, block);
        }
        let chunk = s.take().unwrap();
        let left = memory as usize - s.store.memory_blocks();
        assert_eq!(left, batch, "a tier of {memory}");
        assert!(s.release(chunk));
    }
}

#[test]
fn a_victim_that_is_being_read_stays_until_its_reader_is_done() {
    let mut s = Shelf::new(1, 2);
    let v = s.learn("a", "e", 2).unwrap();
    let chunk = s.fill("a", v, 0).unwrap();
    let reader = s.find(v, 0).unwrap();
    // The one chunk is evicted for the fill, but its reader holds it: no
    // chunk comes free, and the block being fetched is not cached.
    assert!(s.take().is_none());
    assert!(!s.has(v, 0), "evicted from the index");
    assert_eq!(s.x.holds(reader), Some(1), "the reader's hold is good");
    assert_eq!(s.store.memory_blocks(), 0);
    assert!(s.release(reader), "free when the reader is done");
    let again = s.take().unwrap();
    assert_eq!(again.buf(), chunk.buf());
    assert_ne!(again, chunk, "the same buffer, as a new chunk");
    assert_eq!(
        s.insert("a", v, 1, chunk),
        Err(StoreError::Chunk),
        "the old name is refused"
    );
    assert_eq!(s.insert("a", v, 1, again), Ok(()));
    assert!(!s.release(again));
}

#[test]
fn a_reader_of_a_block_whose_object_changed_keeps_its_chunk() {
    let mut s = Shelf::new(2, 2);
    let old = s.learn("a", "e1", 1).unwrap();
    s.keep("a", old, 0);
    let reader = s.find(old, 0).unwrap();
    let new = s.learn("a", "e2", 1).unwrap();
    assert_eq!(s.x.holds(reader), Some(1), "still the reader's");
    assert!(s.find(old, 0).is_none() && s.find(new, 0).is_none());
    assert_eq!(s.x.free_count(), 1, "not free while it is read");
    assert!(s.release(reader));
    assert_eq!(s.x.free_count(), 2);
}

#[test]
fn eviction_makes_a_path_one_the_table_can_give_up() {
    let mut s = Shelf::new(1, 2);
    let a = s.learn("a", "e", 1).unwrap();
    let b = s.learn("b", "e", 1).unwrap();
    s.keep("a", a, 0);
    // Filling `b` evicts `a`'s block: `a` has nothing in memory now.
    s.keep("b", b, 0);
    assert!(!s.has(a, 0) && s.has(b, 0));
    s.know("c", "e", 1);
    assert!(s
        .store
        .known(longshore_s3_cache::store::Path::new(0, b"a"))
        .is_none());
    assert!(s.has(b, 0));
}

#[test]
fn many_blocks_come_and_go_and_each_is_found_under_its_own_key() {
    // Three objects whose blocks are filled and evicted over each other in
    // a tier too small for them: what is found is always the right chunk.
    let mut s = Shelf::new(8, 3);
    let keys = ["a", "b", "c"];
    let versions: Vec<_> = keys.iter().map(|k| s.learn(k, "e", 40).unwrap()).collect();
    let mut where_is = std::collections::HashMap::new();
    for round in 0..120u32 {
        let (which, block) = ((round % 3) as usize, (round * 7) % 40);
        if s.has(versions[which], block) {
            continue;
        }
        let chunk = s.fill(keys[which], versions[which], block).unwrap();
        let _: Option<_> = where_is.insert((which, block), chunk);
    }
    let mut found = 0;
    for ((which, block), chunk) in where_is {
        if let Some(now) = s.find(versions[which], block) {
            assert_eq!(now, chunk, "{} block {block}", keys[which]);
            assert!(!s.release(now));
            found += 1;
        }
    }
    assert_eq!(found, 8, "a full tier");
    assert_eq!(s.store.memory_blocks(), 8);
}

#[test]
fn a_buffer_that_is_not_a_chunk_of_the_tier_is_refused() {
    let mut s = Shelf::new(2, 2);
    let v = s.learn("a", "e", 3).unwrap();
    // Hold counts over the whole class: the buffers of the set planned
    // before the store, the tier's two, and one planned after.
    let mut wide = Extents::new(s.limits.aligned(0), AHEAD + 3);
    let all: Vec<Extent> = (0..AHEAD + 3).map(|_| wide.take().unwrap()).collect();
    let base = s.limits.aligned(0).get();
    let at = |n: u32| *all.iter().find(|e| e.buf().get() == base + n).unwrap();
    let (before, after) = (at(AHEAD - 1), at(AHEAD + 2));
    let (first, last) = (at(AHEAD), at(AHEAD + 1));
    let path = Path::new(0, b"a");
    for outside in [at(0), before, after] {
        let kept = s.store.insert(&mut wide, path, (v, 0), outside);
        assert_eq!(kept, Err(StoreError::Chunk));
    }
    assert_eq!(s.store.memory_blocks(), 0);
    assert_eq!(s.store.insert(&mut wide, path, (v, 0), first), Ok(()));
    assert_eq!(s.store.insert(&mut wide, path, (v, 1), last), Ok(()));
    assert_eq!(s.store.find(&mut wide, v, 1), Some(last));
}

#[test]
fn a_block_number_no_object_has_names_no_block_of_another_version() {
    let mut s = Shelf::new(4, 4);
    let a = s.learn("a", "e", 1).unwrap();
    let b = s.learn("b", "e", 1).unwrap();
    let c = s.learn("c", "e", 1).unwrap();
    for (key, version) in [("a", a), ("b", b), ("c", c)] {
        s.keep(key, version, 0);
    }
    // One past the highest block number: in a key, that is the version's
    // lowest bit.
    let past = u32::try_from(BLOCKS_MOST).unwrap();
    for version in [a, b, c] {
        assert_eq!(s.find(version, past), None);
        assert_eq!(s.find(version, past + 1), None);
        assert_eq!(s.find(version, u32::MAX), None);
        assert!(s.has(version, 0));
    }
}
