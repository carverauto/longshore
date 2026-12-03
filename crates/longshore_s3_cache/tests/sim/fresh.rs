// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `ttl` and `validate`, on the cache's clock: a hit within the period
//! asks nothing; past it, the origin is asked once, and the blocks are
//! served if it confirms, the new object if it does not; a path kept
//! from an earlier run is past its period. Under `validate` every hit
//! asks and no body comes, and a hit whose question fails fails.

use crate::front::{body, get, Front, Plan};
use crate::rig::MS;
use crate::writes::ask;
use longshore_http_client::server::Behavior;

/// The period of `ttl` here.
const PERIOD: u64 = 10_000 * MS;

/// A front of `peers` clients whose cache keeps everything under
/// `modes`, with `bytes` at `k` at the origin.
fn front(peers: u32, modes: &'static str, bytes: &[u8]) -> Front {
    let mut plan = Plan::new(peers, 8);
    plan.modes = Some(modes);
    plan.fills = plan.fills.with_attempts(1);
    let mut f = Front::new(plan);
    let _: String = f.put("k", bytes);
    f
}

/// Client `i` reads `k` whole: its bytes, and how many requests reached
/// the origin for it.
fn read(f: &mut Front, i: usize) -> (Vec<u8>, u64) {
    let before = f.server.requests();
    let (head, got) = ask(f, i, &get("k", ""));
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    (got, f.server.requests() - before)
}

#[test]
fn within_the_period_a_hit_asks_nothing() {
    let bytes = body(1, 300);
    let mut f = front(2, "0: ttl=10s\n", &bytes);
    assert_eq!(read(&mut f, 0), (bytes.clone(), 2), "a HEAD and a GET");
    assert_eq!(read(&mut f, 1), (bytes, 0));
}

#[test]
fn past_the_period_unchanged_the_blocks_are_served_and_the_period_starts_again() {
    let bytes = body(1, 300);
    let mut f = front(3, "0: ttl=10s\n", &bytes);
    let _: (Vec<u8>, u64) = read(&mut f, 0);
    f.wait(PERIOD);
    let blocks = f.cache.fills().counts().blocks();
    assert_eq!(read(&mut f, 1), (bytes.clone(), 1), "one question");
    assert_eq!(f.cache.fills().counts().blocks(), blocks, "no body fetched");
    assert_eq!(read(&mut f, 2), (bytes, 0), "within the new period");
}

#[test]
fn past_the_period_changed_the_read_is_answered_from_the_new_object() {
    let (old, new) = (body(1, 300), body(2, 300));
    let mut f = front(2, "0: ttl=10s\n", &old);
    let _: (Vec<u8>, u64) = read(&mut f, 0);
    let _: String = f.put("k", &new);
    f.wait(PERIOD);
    assert_eq!(read(&mut f, 1).0, new);
    assert_eq!(f.cache.fills().counts().changed(), 1);
}

#[test]
fn a_path_kept_from_an_earlier_run_is_past_its_period() {
    let bytes = body(1, 300);
    let mut f = front(2, "0: ttl=10s\n", &bytes);
    f.restored("k", &bytes);
    assert_eq!(read(&mut f, 0), (bytes.clone(), 1), "confirmed first");
    assert_eq!(read(&mut f, 1), (bytes, 0));
}

#[test]
fn under_validate_every_hit_asks_and_no_body_comes() {
    let bytes = body(1, 300);
    let mut f = front(3, "0: validate\n", &bytes);
    let _: (Vec<u8>, u64) = read(&mut f, 0);
    let (confirms, blocks) = (
        f.cache.fills().counts().confirms(),
        f.cache.fills().counts().blocks(),
    );
    assert_eq!(read(&mut f, 1), (bytes.clone(), 1));
    assert_eq!(read(&mut f, 2), (bytes, 1));
    let counts = f.cache.fills().counts();
    assert_eq!((counts.confirms(), counts.blocks()), (confirms + 2, blocks));
    assert_eq!(f.cache.counts().memory_hits(), 2);
}

#[test]
fn under_validate_a_hit_that_cannot_be_confirmed_fails() {
    let bytes = body(1, 300);
    let mut f = front(3, "0: validate\n", &bytes);
    let _: (Vec<u8>, u64) = read(&mut f, 0);
    f.server.script(Behavior::CloseBeforeResponse);
    let (head, doc) = ask(&mut f, 1, &get("k", ""));
    assert!(head.starts_with("HTTP/1.1 503 "), "{head}");
    assert!(
        !doc.windows(bytes.len()).any(|w| w == &bytes[..]),
        "no cached byte"
    );
    // The path is kept, and the next read is confirmed and served.
    assert_eq!(read(&mut f, 2), (bytes, 1));
}
