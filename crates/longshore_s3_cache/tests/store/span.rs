// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Block arithmetic, case by case; `props` has it for any range.

use longshore_s3_cache::store::{block_count, block_len, pieces, Piece};

const B: u32 = 100;

/// The pieces of a range. No range here has ten: a walk that reaches ten
/// is one that does not end.
fn of(first: u64, last: u64, size: u64) -> Vec<(u64, u32, u32)> {
    let piece = |p: Piece| (p.block(), p.off(), p.bytes());
    let all: Vec<_> = pieces(first, last, size, B).take(10).map(piece).collect();
    assert!(all.len() < 10, "a walk without end");
    all
}

#[test]
fn an_object_has_a_block_for_every_started_hundred_bytes() {
    for (size, count) in [
        (0, 0),
        (1, 1),
        (99, 1),
        (100, 1),
        (101, 2),
        (250, 3),
        (300, 3),
    ] {
        assert_eq!(block_count(size, B), count, "{size} bytes");
    }
}

#[test]
fn the_last_block_holds_what_is_left() {
    assert_eq!(block_len(250, B, 0), 100);
    assert_eq!(block_len(250, B, 1), 100);
    assert_eq!(block_len(250, B, 2), 50, "the last, short");
    assert_eq!(block_len(250, B, 3), 0, "past the end");
    assert_eq!(block_len(300, B, 2), 100, "the last, whole");
    assert_eq!(block_len(300, B, 3), 0);
    assert_eq!(block_len(1, B, 0), 1);
    assert_eq!(block_len(0, B, 0), 0, "an empty object has no block");
    assert_eq!(block_len(u64::MAX, B, u64::MAX), 0, "no overflow");
}

#[test]
fn a_range_inside_one_block_is_one_piece() {
    assert_eq!(of(110, 119, 1000), [(1, 10, 10)]);
    assert_eq!(of(0, 0, 1000), [(0, 0, 1)]);
    assert_eq!(of(100, 199, 1000), [(1, 0, 100)], "a whole block");
    assert_eq!(of(199, 199, 1000), [(1, 99, 1)], "its last byte");
}

#[test]
fn a_range_over_several_blocks_has_a_piece_in_each() {
    assert_eq!(of(150, 349, 1000), [(1, 50, 50), (2, 0, 100), (3, 0, 50)]);
    assert_eq!(of(99, 100, 1000), [(0, 99, 1), (1, 0, 1)]);
    assert_eq!(of(0, 299, 300), [(0, 0, 100), (1, 0, 100), (2, 0, 100)]);
}

#[test]
fn a_range_is_cut_at_the_objects_end() {
    assert_eq!(of(200, 999, 250), [(2, 0, 50)]);
    assert_eq!(of(0, u64::MAX, 150), [(0, 0, 100), (1, 0, 50)]);
    assert_eq!(of(249, 249, 250), [(2, 49, 1)], "the last byte");
}

#[test]
fn a_range_past_the_end_or_backwards_has_no_piece() {
    assert_eq!(of(250, 300, 250), []);
    assert_eq!(of(251, 251, 250), []);
    assert_eq!(of(10, 9, 250), []);
    assert_eq!(of(0, 0, 0), [], "an empty object");
    assert_eq!(of(u64::MAX, u64::MAX, u64::MAX), []);
}
