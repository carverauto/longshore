// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! GetObject and HeadObject of an object described by every header the
//! origin keeps: whole, from memory and from disk, and each form of a
//! range, under `immutable`, `validate` and no mode.

use crate::cases::{agree, bytes, key, rounds, seeded, via, META};
use crate::front::BLOCK;
use crate::judge::{same_answer, Via};
use crate::twin::{in_memory, on_disk, Ask, Pair, Twin};

/// Whole reads of `name` under `prefix`, a miss then hits.
fn whole(prefix: &str) {
    let k = key(prefix, "k");
    let mut t = seeded(in_memory(), &k, META, 1000);
    rounds(&mut t, &k, "", via(prefix));
}

#[test]
fn get_and_head_whole_under_immutable_match_the_origin() {
    whole("imm/");
}

#[test]
fn get_and_head_whole_under_validate_match_the_origin() {
    whole("val/");
}

#[test]
fn get_and_head_whole_under_no_mode_match_the_origin() {
    whole("raw/");
}

#[test]
fn a_hit_from_memory_matches_the_origin() {
    let k = key("imm/", "k");
    let mut t = seeded(in_memory(), &k, META, 1000);
    let _: Pair = agree(&mut t, "the miss", &Ask::get(&k, ""), Via::Tier);
    let before = t.hits();
    let _: Pair = agree(&mut t, "the hit", &Ask::get(&k, ""), Via::Tier);
    assert_eq!(t.hits().0, before.0 + 1, "a hit from memory");
}

/// Reads of `k` (one block and some), then of two other objects, which
/// push it to disk; then `ask` of it, which must be a hit from disk.
fn from_disk(prefix: &str, ask_of: fn(&str) -> Ask<'_>) {
    let k = key(prefix, "k");
    let mut t = seeded(on_disk(), &k, META, BLOCK as usize + 300);
    for other in ["x", "y"] {
        let o = key(prefix, other);
        let _: crate::twin::Answer = t.seed(&o, "", &bytes(BLOCK as usize));
    }
    let _: Pair = agree(&mut t, "the miss", &Ask::get(&k, ""), via(prefix));
    for other in ["x", "y"] {
        let o = key(prefix, other);
        let _: Pair = agree(&mut t, "another", &Ask::get(&o, ""), via(prefix));
    }
    t.cached.steps(50);
    let before = t.hits();
    let ask = ask_of(&k);
    let _: Pair = agree(&mut t, "from disk", &ask, via(prefix));
    assert!(
        t.hits().1 > before.1,
        "a hit from disk: {before:?} {:?}",
        t.hits()
    );
}

#[test]
fn a_get_from_disk_under_immutable_matches_the_origin() {
    from_disk("imm/", |k| Ask::get(k, ""));
}

#[test]
fn a_get_from_disk_under_validate_matches_the_origin() {
    from_disk("val/", |k| Ask::get(k, ""));
}

#[test]
fn a_range_from_disk_under_immutable_matches_the_origin() {
    from_disk("imm/", |k| Ask::get(k, "Range: bytes=100-199\r\n"));
}

/// Reads of a range of `k` (2.5 blocks) under `prefix` with `range`,
/// a miss then a hit, each held to the origin's.
fn ranged(prefix: &str, range: &str) {
    let k = key(prefix, "k");
    let mut t = seeded(
        in_memory(),
        &k,
        META,
        2 * BLOCK as usize + BLOCK as usize / 2,
    );
    let header = format!("Range: {range}\r\n");
    for n in 0..2 {
        let what = format!("{range} of {k}, {n}");
        let _: Pair = agree(&mut t, &what, &Ask::get(&k, &header), via(prefix));
    }
}

#[test]
fn a_closed_range_under_immutable_matches_the_origin() {
    ranged("imm/", "bytes=0-9");
}

#[test]
fn a_closed_range_under_validate_matches_the_origin() {
    ranged("val/", "bytes=0-9");
}

#[test]
fn a_closed_range_under_no_mode_matches_the_origin() {
    ranged("raw/", "bytes=0-9");
}

#[test]
fn a_range_across_a_block_boundary_matches_the_origin() {
    let range = format!("bytes={}-{}", BLOCK - 6, BLOCK + 9);
    ranged("imm/", &range);
}

#[test]
fn a_range_past_the_end_is_cut_to_the_object_as_the_origin_cuts_it() {
    let end = 4 * BLOCK;
    ranged("imm/", &format!("bytes={}-{end}", 2 * BLOCK));
}

#[test]
fn many_ranges_are_answered_whole_as_s3_answers_them() {
    // S3 serves one range a request; asked for more, it sends the whole.
    ranged("imm/", "bytes=0-1,5-6");
}

#[test]
fn a_range_that_does_not_parse_is_answered_whole() {
    ranged("imm/", "bytes=abc");
}

/// The cache's answer to `cached` held to the origin's to `direct`,
/// which asks the same bytes in the closed form the in-tree origin
/// knows: S3 answers both alike.
fn same_bytes(prefix: &str, cached: &str, direct: &str) {
    let k = key(prefix, "k");
    let mut t = seeded(in_memory(), &k, META, 1000);
    let (c, d) = (
        format!("Range: {cached}\r\n"),
        format!("Range: {direct}\r\n"),
    );
    for n in 0..2 {
        let pair = t.pair(&Ask::get(&k, &d), &Ask::get(&k, &c));
        same_answer(&format!("{cached} of {k}, {n}"), &pair, via(prefix), false);
    }
}

#[test]
fn an_open_range_is_answered_as_its_closed_form() {
    same_bytes("imm/", "bytes=990-", "bytes=990-999");
}

#[test]
fn a_suffix_range_is_answered_as_its_closed_form() {
    same_bytes("imm/", "bytes=-10", "bytes=990-999");
}

/// A GET and a HEAD of a key under `prefix` that is not there.
fn missing(t: &mut Twin, prefix: &str) {
    let k = key(prefix, "missing");
    let _: Pair = agree(t, "GET of nothing", &Ask::get(&k, ""), Via::Relay);
    let _: Pair = agree(t, "HEAD of nothing", &Ask::head(&k, ""), Via::Relay);
}

#[test]
fn a_missing_key_under_immutable_is_the_origins_404() {
    missing(&mut in_memory(), "imm/");
}

#[test]
fn a_missing_key_under_validate_is_the_origins_404() {
    missing(&mut in_memory(), "val/");
}

#[test]
fn a_missing_key_under_no_mode_is_the_origins_404() {
    missing(&mut in_memory(), "raw/");
}

#[test]
fn a_key_deleted_around_the_cache_under_validate_is_the_origins_404() {
    let k = key("val/", "k");
    let mut t = seeded(in_memory(), &k, META, 1000);
    rounds(&mut t, &k, "", Via::Tier);
    for side in 0..2 {
        let _: crate::twin::Answer = t.origin_only(side, &Ask::of("DELETE", &k, "", b""));
    }
    let _: Pair = agree(&mut t, "GET after", &Ask::get(&k, ""), Via::Relay);
    let _: Pair = agree(&mut t, "HEAD after", &Ask::head(&k, ""), Via::Relay);
}
