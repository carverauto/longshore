// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A full disk tier: the policy's victims are dropped for the block that
//! comes, a batch at a time.

use crate::deck::{self, Deck};
use crate::scripted::{Scripted, Told};
use crate::shelf::BLOCK;
use longshore_common::io::extents::Extent;
use longshore_s3_cache::store::StoreError;

/// A deck of `memory` chunks and a disk tier of `disk` chunks on one
/// drive, with the test's policy.
fn deck(memory: u32, disk: u32) -> Deck<Scripted> {
    Deck::ready(deck::sizes(memory, 8, (disk, 1)), Scripted::default())
}

/// What the policy was told since the last look.
fn told(d: &mut Deck<Scripted>) -> Vec<Told> {
    d.s.store.policy_mut().take()
}

#[test]
fn a_full_disk_tier_drops_its_policys_victims_for_the_next_block() {
    let mut d = deck(4, 2);
    let v = d.s.learn("a", "e", 4).unwrap();
    for block in 0..2 {
        let _: Extent = d.keep("a", v, block);
        d.demote(v, block);
    }
    assert_eq!(d.s.store.disk_blocks(), 2);
    let _: Vec<Told> = told(&mut d);
    // A third: the policy gives up disk chunk 0, and chunks that hold
    // nothing or do not exist are passed over.
    let third = d.keep("a", v, 2);
    let third = d.s.number(third);
    d.s.store.policy_mut().disk_next = vec![0];
    d.demote(v, 2);
    let after: Vec<Told> = told(&mut d)
        .into_iter()
        .filter(|t| !matches!(t, Told::Hit(_) | Told::Admit(_) | Told::Victims(_)))
        .collect();
    assert_eq!(
        after,
        [
            Told::DiskVictims(1),
            Told::DiskLeave(0),
            Told::Leave(third),
            Told::DiskAdmit(0)
        ]
    );
    assert_eq!(d.s.store.disk_blocks(), 2);
    assert_eq!(d.read(v, 0), Err(StoreError::NotOnDisk), "given up");
    let (chunk, ok) = d.read_back(v, 2);
    assert!(ok && d.holds(chunk, v, 2, BLOCK as usize));
    assert!(d.s.release(chunk));
    // A fourth, and the policy names nothing it can give up: the memory
    // victim is dropped.
    let fourth = d.keep("a", v, 3);
    let fourth = d.s.number(fourth);
    let _: Vec<Told> = told(&mut d);
    d.s.store.policy_mut().disk_next = vec![99];
    d.demote(v, 3);
    let dropped: Vec<Told> = told(&mut d)
        .into_iter()
        .filter(|t| !matches!(t, Told::Hit(_) | Told::Victims(_)))
        .collect();
    assert_eq!(dropped, [Told::DiskVictims(1), Told::Leave(fourth)]);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 2));
}

#[test]
fn a_disk_eviction_takes_a_sixteenth_of_the_tier() {
    // 32 chunks on disk: two victims at a time, whatever the policy names.
    let mut d = deck(4, 32);
    let v = d.s.learn("a", "e", 40).unwrap();
    for block in 0..32 {
        let _: Extent = d.keep("a", v, block);
        d.demote(v, block);
    }
    assert_eq!(d.s.store.disk_blocks(), 32);
    let _: Vec<Told> = told(&mut d);
    let _: Extent = d.keep("a", v, 32);
    d.s.store.policy_mut().disk_next = vec![5, 6, 7];
    d.demote(v, 32);
    let left: Vec<Told> = told(&mut d)
        .into_iter()
        .filter(|t| matches!(t, Told::DiskVictims(_) | Told::DiskLeave(_)))
        .collect();
    assert_eq!(
        left,
        [Told::DiskVictims(2), Told::DiskLeave(5), Told::DiskLeave(6)]
    );
    assert_eq!(d.s.store.disk_blocks(), 31);
}
