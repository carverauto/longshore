// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The block table against a map: keys that fall together, gaps left by
//! removals closed, and nothing found that was not entered.

use super::{Blocks, Place};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::BufId;
use std::collections::HashMap;

/// Places to tell apart: one chunk each.
fn places(n: u32) -> Vec<Place> {
    let mut x = Extents::new(BufId::new(0), n);
    let chunks: Vec<Extent> = (0..n).map(|_| x.take().unwrap()).collect();
    chunks.into_iter().map(Place::Memory).collect()
}

/// A stream of numbers, the same each run.
fn stream(mut state: u64) -> impl FnMut() -> u64 {
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    }
}

#[test]
fn a_block_entered_is_found_and_one_removed_is_not() {
    let p = places(3);
    let mut t = Blocks::new(4, 0);
    assert_eq!((t.len(), t.get(7)), (0, None));
    assert!(t.insert(7, p[0]) && t.insert(9, p[1]));
    assert_eq!(
        (t.get(7), t.get(9), t.get(8)),
        (Some(p[0]), Some(p[1]), None)
    );
    assert_eq!(t.len(), 2);
    assert!(!t.insert(7, p[2]), "entered once");
    assert_eq!((t.get(7), t.len()), (Some(p[0]), 2), "and not replaced");
    assert_eq!(t.remove(7), Some(p[0]));
    assert_eq!((t.get(7), t.get(9), t.len()), (None, Some(p[1]), 1));
    assert_eq!(t.remove(7), None, "not there any more");
    assert_eq!(t.len(), 1);
}

#[test]
fn a_table_holds_a_block_a_chunk_and_no_more() {
    let p = places(1);
    // Four chunks: eight slots, of which half may be used.
    let mut t = Blocks::new(4, 0);
    for key in 1..=4 {
        assert!(t.insert(key, p[0]), "key {key}");
    }
    assert!(!t.insert(5, p[0]), "a fifth has no chunk to be in");
    assert_eq!((t.len(), t.get(5)), (4, None));
    assert_eq!(t.remove(2), Some(p[0]));
    assert!(t.insert(5, p[0]), "room again");
    // The smallest table still has room for a few.
    let mut small = Blocks::new(1, 0);
    assert!((1..=4).all(|key| small.insert(key, p[0])));
    assert!(!small.insert(5, p[0]));
}

#[test]
fn a_table_agrees_with_a_map_whatever_is_entered_and_removed() {
    for seed in [0, 1, 0xdead_beef, u64::MAX] {
        let p = places(64);
        let mut t = Blocks::new(64, seed);
        let mut model: HashMap<u64, Place> = HashMap::new();
        let mut next = stream(seed | 1);
        for round in 0..4_000 {
            // Few distinct keys, close together: many share a home.
            let key = 1 + next() % 90;
            if next().is_multiple_of(3) {
                assert_eq!(t.remove(key), model.remove(&key), "round {round}");
            } else {
                let place = p[(next() % 64) as usize];
                let fits = !model.contains_key(&key) && model.len() < 64;
                assert_eq!(t.insert(key, place), fits, "round {round}");
                if fits {
                    let _: Option<Place> = model.insert(key, place);
                }
            }
            assert_eq!(t.len(), model.len());
            if round % 50 == 0 {
                for probe in 1..=90 {
                    assert_eq!(t.get(probe), model.get(&probe).copied(), "key {probe}");
                }
            }
        }
    }
}

#[test]
fn removing_one_of_a_run_leaves_the_rest_to_be_found() {
    // Every order of removal from a full table of a few keys, at several
    // seeds: runs of every shape, wrapped round the end among them.
    let p = places(1);
    for seed in 0..40 {
        for gone in 1..=4u64 {
            let mut t = Blocks::new(4, seed);
            for key in 1..=4 {
                assert!(t.insert(key * 0x1_0000_0001, p[0]));
            }
            assert!(t.remove(gone * 0x1_0000_0001).is_some());
            for key in (1..=4).filter(|k| *k != gone) {
                assert!(
                    t.get(key * 0x1_0000_0001).is_some(),
                    "seed {seed}: {key} lost with {gone}"
                );
            }
            assert_eq!(t.len(), 3);
        }
    }
}

/// How many of a table's slots the probes for `keys` start at.
fn homes(t: &Blocks, keys: impl Iterator<Item = u64>) -> usize {
    let distinct: std::collections::HashSet<usize> = keys.map(|key| t.home(key)).collect();
    distinct.len()
}

#[test]
fn keys_that_differ_in_any_part_start_their_probes_apart() {
    // 512 keys in 1024 slots: thrown at random they would start at some
    // 400 of them. Whatever the seed, the blocks of one version do, and
    // so does one block of many versions, whose keys differ in their high
    // bits alone.
    for seed in [0, 1, 0x0f0f_0f0f_0f0f_0f0f, 0xdead_beef, u64::MAX] {
        let t = Blocks::new(512, seed);
        let blocks = homes(&t, (0..512).map(|n| (7 << 24) + n));
        let versions = homes(&t, (1..=512).map(|v| v << 24));
        let last_blocks = homes(&t, (1..=512).map(|v| (v << 24) + 0xff_ffff));
        assert!(blocks > 300, "seed {seed:#x}: blocks at {blocks} slots");
        assert!(
            versions > 300,
            "seed {seed:#x}: versions at {versions} slots"
        );
        assert!(last_blocks > 300, "seed {seed:#x}: at {last_blocks} slots");
    }
}

#[test]
fn a_table_cleared_holds_no_block_and_takes_them_again() {
    let p = places(1);
    let mut t = Blocks::new(4, 3);
    for key in 1..=4 {
        assert!(t.insert(key, p[0]));
    }
    assert!(t.put(2, Place::Disk(9)) && !t.put(5, Place::Disk(9)));
    assert_eq!(t.get(2), Some(Place::Disk(9)));
    t.clear();
    assert_eq!(t.len(), 0);
    assert!((1..=4).all(|key| t.get(key).is_none()));
    for key in 1..=4 {
        assert!(t.insert(key, p[0]), "key {key}");
    }
    assert!(!t.insert(5, p[0]));
}
