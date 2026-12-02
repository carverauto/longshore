// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property tests (Hegel): the pieces of any range are exactly its bytes,
//! and whatever is done to a store, a block found is the one that was
//! kept under that version and number, and the books agree.
//!
//! Every property draws from a seed derived from its name, so a run is the
//! same each time, and keeps no database of examples in the crate.

use crate::shelf::{Shelf, BLOCK};
use hegel::generators as gs;
use hegel::TestCase;
use longshore_common::io::extents::Extent;
use longshore_s3_cache::store::{block_count, block_len, pieces, Version};
use std::collections::HashMap;

fn below(tc: &TestCase, n: u64) -> u64 {
    tc.draw(gs::integers::<u64>().min_value(0).max_value(n))
}

#[hegel::test(derandomize = true, database = None::<String>)]
fn the_pieces_of_a_range_are_its_bytes_and_no_others(tc: TestCase) {
    let block = tc.draw(gs::sampled_from(vec![1u32, 7, 64, 100, 4096]));
    let size = below(&tc, 2000);
    let (first, last) = (below(&tc, 2200), below(&tc, 2200));
    // Byte by byte: which block each byte of the range lies in.
    let end = if last < size { last + 1 } else { size };
    let wanted: Vec<u64> = (first..end.max(first)).collect();
    let mut got = Vec::new();
    let mut before = None;
    // A range of 2200 bytes at most has no more pieces than that: a walk
    // that goes on is one that does not end.
    for (n, piece) in pieces(first, last, size, block).enumerate() {
        assert!(n < 2200, "a walk without end");
        assert!(piece.bytes() > 0, "no empty piece");
        assert!(before < Some(piece.block()), "one piece a block, in order");
        before = Some(piece.block());
        let within = block_len(size, block, piece.block());
        assert!(piece.off() + piece.bytes() <= within, "inside its block");
        let start = piece.block() * u64::from(block) + u64::from(piece.off());
        got.extend(start..start + u64::from(piece.bytes()));
    }
    assert_eq!(got, wanted);
    // And the blocks' lengths add up to the object.
    let count = block_count(size, block);
    let total: u64 = (0..count)
        .map(|n| u64::from(block_len(size, block, n)))
        .sum();
    assert_eq!(total, size);
    assert_eq!(block_len(size, block, count), 0);
}

/// What the test knows of one object: its current version and size in
/// blocks.
#[derive(Clone, Copy)]
struct Object {
    version: Version,
    blocks: u64,
}

#[hegel::test(derandomize = true, database = None::<String>)]
fn a_block_found_is_the_block_that_was_kept(tc: TestCase) {
    let memory = tc.draw(gs::integers::<u32>().min_value(1).max_value(6));
    let paths = tc.draw(gs::integers::<u32>().min_value(1).max_value(4));
    let mut s = Shelf::new(memory, paths);
    let keys = ["a", "b", "c", "d", "e"];
    let mut objects: HashMap<&str, Object> = HashMap::new();
    // Every block ever kept: the chunk it went into.
    let mut kept: HashMap<(Version, u32), Extent> = HashMap::new();
    let mut versions = Vec::new();
    for _ in 0..below(&tc, 60) {
        let key = keys[below(&tc, 4) as usize];
        match below(&tc, 4) {
            0 => {
                let blocks = below(&tc, 5);
                let etag = format!("e{}", below(&tc, 2));
                if let Ok(version) = s.learn(key, &etag, blocks) {
                    let again = objects.get(key).is_some_and(|o| o.version == version);
                    assert!(
                        again || !versions.contains(&version),
                        "a version given twice"
                    );
                    versions.push(version);
                    let _: Option<_> = objects.insert(key, Object { version, blocks });
                } else {
                    // Refused for want of a slot: nothing of it is known.
                    assert!(!objects.contains_key(key));
                }
                // A path the table gave up is no longer known.
                objects.retain(|k, _| {
                    s.store
                        .known(longshore_s3_cache::store::Path::new(0, k.as_bytes()))
                        .is_some()
                });
            }
            1 => {
                assert_eq!(s.forget(key), objects.remove(key).is_some());
            }
            2 => {
                if let Some(o) = objects.get(key).copied() {
                    let block = below(&tc, 5) as u32;
                    if let Ok(chunk) = s.fill(key, o.version, block) {
                        assert!(u64::from(block) < o.blocks, "a block the object has");
                        let _: Option<_> = kept.insert((o.version, block), chunk);
                    }
                }
            }
            _ => {
                let version = versions.get(below(&tc, 8) as usize).copied();
                let block = below(&tc, 5) as u32;
                if let Some(chunk) = version.and_then(|v| s.find(v, block)) {
                    let version = version.unwrap();
                    assert_eq!(kept.get(&(version, block)), Some(&chunk), "another's chunk");
                    let current = objects.values().any(|o| o.version == version);
                    assert!(current, "a block of a version no path is at");
                    assert!(!s.release(chunk));
                }
            }
        }
    }
    assert!(s.store.memory_blocks() <= memory as usize);
    assert!(s.store.paths() <= paths as usize);
    let _: u32 = BLOCK;
}
