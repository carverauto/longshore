// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The reserve: a store that is to save its memory tier at a planned stop
//! caches no more blocks, in both tiers together, than its disk tier has
//! chunks, so that every block in memory has a chunk on disk to go to.

use crate::deck::{self, Deck};
use crate::scripted::{Scripted, Told};
use crate::shelf::BLOCK;
use longshore_common::io::extents::Extent;
use longshore_s3_cache::store::{Clock, StoreError, StoreSizes, Version};

/// Four chunks in memory and four on one drive, a log, and room kept for
/// a save.
fn sizes() -> StoreSizes {
    deck::sizes(4, 8, (4, 1)).with_log().with_save()
}

/// What the policy was told since the last look.
fn told(d: &mut Deck<Scripted>) -> Vec<Told> {
    d.s.store.policy_mut().take()
}

/// A deck of `sizes` with two blocks of `a` on disk and its other two in
/// memory: as many blocks as the disk tier has chunks.
fn full(sizes: StoreSizes) -> (Deck<Scripted>, Version) {
    let mut d = Deck::ready(sizes, Scripted::default());
    let v = d.s.learn("a", "e", 4).unwrap();
    for block in 0..2 {
        let _: Extent = d.keep("a", v, block);
        d.demote(v, block);
    }
    for block in 2..4 {
        let _: Extent = d.keep("a", v, block);
    }
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (2, 2));
    let _: Vec<Told> = told(&mut d);
    (d, v)
}

#[test]
fn a_block_one_too_many_takes_the_place_of_a_victim_on_disk() {
    let (mut d, v) = full(sizes());
    let w = d.s.learn("b", "e", 2).unwrap();
    // A fifth block: the policy gives up disk chunk 1.
    d.s.store.policy_mut().disk_next = vec![1];
    let kept = d.keep("b", w, 0);
    let kept = d.s.number(kept);
    let after: Vec<Told> = told(&mut d)
        .into_iter()
        .filter(|t| !matches!(t, Told::Victims(_)))
        .collect();
    assert_eq!(
        after,
        [Told::DiskVictims(1), Told::DiskLeave(1), Told::Admit(kept)]
    );
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (3, 1));
    assert_eq!(d.read(v, 1), Err(StoreError::NotOnDisk), "given up");
    assert!(d.s.has(w, 0));
    // The other block on disk is as it was.
    let (chunk, ok) = d.read_back(v, 0);
    assert!(ok && d.holds(chunk, v, 0, BLOCK as usize));
}

#[test]
fn a_block_that_finds_no_room_is_not_cached() {
    let (mut d, _) = full(sizes());
    let w = d.s.learn("b", "e", 2).unwrap();
    // The policy gives nothing up.
    let chunk = d.s.take().unwrap();
    assert_eq!(d.s.insert("b", w, 0, chunk), Err(StoreError::Full));
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (2, 2));
    assert_eq!(
        d.s.x.holds(chunk),
        Some(1),
        "the chunk is the caller's alone"
    );
    assert!(d.s.release(chunk));
    assert!(told(&mut d).contains(&Told::DiskVictims(1)));
    // Nor a chunk that holds nothing, or does not exist.
    d.s.store.policy_mut().disk_next = vec![3, 99];
    let again = d.s.take().unwrap();
    assert_eq!(d.s.insert("b", w, 0, again), Err(StoreError::Full));
    assert!(d.s.release(again));
}

#[test]
fn a_block_refused_for_another_reason_costs_no_victim() {
    let (mut d, v) = full(sizes());
    d.s.store.policy_mut().disk_next = vec![1];
    let chunk = d.s.take().unwrap();
    // The block is cached already; no such block; a version that is past.
    assert_eq!(d.s.insert("a", v, 2, chunk), Err(StoreError::Present));
    assert_eq!(d.s.insert("a", v, 9, chunk), Err(StoreError::NoSuchBlock));
    assert!(d.s.release(chunk));
    assert_eq!(d.s.store.disk_blocks(), 2);
    assert!(!told(&mut d).contains(&Told::DiskVictims(1)));
}

#[test]
fn blocks_that_move_between_the_tiers_need_no_room() {
    let (mut d, v) = full(sizes());
    // From disk to memory, and from memory to disk: as many as before.
    d.s.store.policy_mut().promote = true;
    let (chunk, ok) = d.read_back(v, 0);
    assert!(ok && !d.s.release(chunk));
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (3, 1));
    d.demote(v, 2);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (2, 2));
    assert!(!told(&mut d).contains(&Told::DiskVictims(1)));
    // And with a block gone there is room for one.
    assert!(d.s.forget("a"));
    let w = d.s.learn("b", "e", 2).unwrap();
    let _: Extent = d.keep("b", w, 0);
    assert!(!told(&mut d).contains(&Told::DiskVictims(1)));
}

#[test]
fn a_store_that_saves_nothing_keeps_no_room() {
    // The same, with no room kept: a fifth block is cached beside the
    // four, and the policy is not asked.
    let (mut d, _) = full(deck::sizes(4, 8, (4, 1)).with_log());
    let w = d.s.learn("b", "e", 2).unwrap();
    let _: Extent = d.keep("b", w, 0);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (3, 2));
    assert!(!told(&mut d).contains(&Told::DiskVictims(1)));
}

#[test]
fn whatever_a_store_does_its_memory_tier_would_fit_on_disk() {
    // The default policy, and a run of fills, reads and changes in tiers
    // too small for it: the books, checked after every call, say that
    // the blocks cached never number more than the disk tier's chunks.
    let mut d = Deck::closed(sizes(), Clock::with_disk(6, 4), 7);
    d.open();
    let keys = ["a", "b", "c"];
    let mut dice = 0x9e37_79b9_7f4a_7c15u64;
    let mut most = 0;
    for round in 0..600u64 {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        let key = keys[(dice % 3) as usize];
        let block = (dice >> 8) as u32 % 3;
        let etag = format!("e{}", round / 150);
        let Ok(v) = d.s.learn(key, &etag, 3) else {
            continue;
        };
        if let Some(chunk) = d.s.find(v, block) {
            let _: bool = d.s.release(chunk);
        } else if let Ok(chunk) = d.read(v, block) {
            d.settle();
            let _: bool = d.s.release(chunk);
        } else {
            let _: Option<Extent> = d.fill(key, v, block).ok();
        }
        if dice >> 20 & 3 == 0 {
            d.settle();
        }
        let _: Vec<longshore_s3_cache::store::StoreEvent> = d.take();
        let cached = d.s.store.memory_blocks() + d.s.store.disk_blocks();
        assert!(cached <= 4, "round {round}: {cached} blocks");
        most = most.max(cached);
    }
    assert_eq!(most, 4, "the tiers were full");
    assert!(
        d.s.store.counts().disk_dropped() > 0,
        "and gave up blocks for others"
    );
}
