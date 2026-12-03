// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Blocks fetched from the origin: one GET a block, of exactly its
//! bytes, into the chunk it is served from, and entered only when the
//! answer is the block.

use super::drive::{Drive, WHOLE};
use super::origin::body;
use longshore_common::io::Io;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillSizes, Outcome};

/// Three blocks, the last one short.
const THREE: usize = 2 * WHOLE + 1000;

fn drive() -> Drive {
    Drive::new(8, FillSizes::new(8, 128))
}

#[test]
fn a_block_is_fetched_into_the_chunk_it_is_served_from() {
    let (mut d, bytes) = (drive(), body(1, THREE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    let before = d.w.server.requests();
    assert!(d.want("a", 1, 7).is_ok());
    // One fetch, into a chunk of the store that the fetch holds.
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 1));
    let held: Vec<_> = d.fills.held().collect();
    assert_eq!(held.len(), 1);
    assert_eq!(d.settle(), [(7, Outcome::Filled)]);
    assert_eq!(d.w.server.requests(), before + 1);
    // No staging buffer: the chunk it was received into is the chunk
    // the store serves it from.
    let found = d.w.store.find(&mut d.w.x, version, 1).expect("the block");
    assert_eq!(found.buf(), held[0].buf());
    assert_eq!(d.w.io.buf(found.buf())[..WHOLE], bytes[WHOLE..2 * WHOLE]);
    assert!(!d.w.store.release(&mut d.w.x, found));
    assert_eq!(d.fills.held().count(), 0);
    assert_eq!(d.w.store.memory_blocks(), 1);
    let counts = d.fills.counts();
    assert_eq!(
        (counts.blocks(), counts.sights(), counts.filled()),
        (1, 1, 2)
    );
}

#[test]
fn the_last_block_is_as_long_as_what_is_left() {
    let (mut d, bytes) = (drive(), body(2, THREE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    assert!(d.want("a", 2, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    assert_eq!(d.cached(version, 2, 1000).unwrap(), bytes[2 * WHOLE..]);
}

#[test]
fn a_hundred_requests_are_one_fetch() {
    let (mut d, bytes) = (drive(), body(3, THREE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    let before = d.w.server.requests();
    for tag in 0..100 {
        assert!(d.want("a", 0, tag).is_ok());
    }
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 100));
    let all: Vec<(u64, Outcome)> = (0..100).map(|tag| (tag, Outcome::Filled)).collect();
    assert_eq!(d.settle(), all);
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!(d.cached(version, 0, WHOLE).unwrap(), bytes[..WHOLE]);
    assert_eq!(d.fills.counts().blocks(), 1);
}

#[test]
fn four_cold_blocks_are_four_fetches_at_once() {
    let (mut d, bytes) = (drive(), body(4, 4 * WHOLE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    let free = d.free_chunks();
    for block in 0..4 {
        assert!(d.want("a", block, u64::from(block)).is_ok());
    }
    assert_eq!(d.fills.in_flight(), 4);
    assert_eq!(d.free_chunks(), free - 4);
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    let all: Vec<(u64, Outcome)> = (0..4).map(|tag| (tag, Outcome::Filled)).collect();
    assert_eq!(answers, all);
    for block in 0..4 {
        let from = block as usize * WHOLE;
        let cached = d.cached(version, block, WHOLE).unwrap();
        assert_eq!(cached, bytes[from..from + WHOLE], "block {block}");
    }
}

#[test]
fn an_object_of_one_block_is_checked_against_its_checksum() {
    let sizes = FillSizes::new(8, 8).with_attempts(1);
    let (mut d, bytes) = (Drive::new(8, sizes), body(5, 900));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    let free = d.free_chunks();
    // Damage in transit, which the origin's checksum shows.
    d.w.server.script(Behavior::FlipBit(5));
    assert!(d.want("a", 0, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Failed(Failure::Body))]);
    assert_eq!(d.cached(version, 0, 900), None);
    assert_eq!((d.w.store.memory_blocks(), d.free_chunks()), (0, free));
    assert_eq!(d.fills.counts().wrong(), 1);
    // The next request fetches anew, and the bytes are the object's.
    assert!(d.want("a", 0, 2).is_ok());
    assert_eq!(d.settle(), [(2, Outcome::Filled)]);
    assert_eq!(d.cached(version, 0, 900).unwrap(), bytes);
}
