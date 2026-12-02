// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Slow and silent clients: one that stops reading in the middle of an
//! answer, one that never finishes its head, and one that says nothing
//! after its answer. Each is closed at the cache's bound, and what it
//! held is let go of.

use crate::front::{body, get, Front, Plan, BLOCK};
use crate::peer::{At, End};
use crate::rig::{ADDR, MS};
use longshore_common::io::Io;

#[test]
fn a_client_that_stops_reading_is_closed_at_the_bound_and_its_chunks_let_go() {
    let mut f = Front::new(Plan::new(2, 8));
    let len = 4 * BLOCK as usize;
    let bytes = body(2, len);
    let _: String = f.put("long", &bytes);
    f.peers[0].start_stalling(&mut f.io, ADDR, &get("long", ""), 1_000);
    // Long enough for the body to fill what the network holds, not for
    // the bound.
    f.wait(300 * MS);
    assert_eq!(f.peers[0].at, At::Stalled);
    assert_eq!(f.cache.open(), 1, "still being answered");
    assert!(f.cache.counts().body_bytes() < len as u64);
    let start = f.io.now_ns();
    for _ in 0..1_000 {
        if f.cache.open() == 0 {
            break;
        }
        f.step();
    }
    assert_eq!(f.broken, None);
    assert_eq!(f.cache.open(), 0, "closed");
    let waited = f.io.now_ns() - start;
    assert!((1_000 * MS..3_000 * MS).contains(&waited), "{waited} ns");
    let ended = f.cache.counts();
    assert_eq!((ended.timed_out(), ended.cut(), ended.reads()), (1, 1, 0));
    // Another client reads the same, whole.
    f.start(1, &get("long", ""), 1_000_000);
    f.wait(500 * MS);
    assert!(f.received(1).ends_with(&bytes));
    assert!(f.let_go(&["long"]), "every chunk either held let go of");
}

#[test]
fn a_client_that_never_finishes_its_head_is_closed_at_the_bound() {
    let mut f = Front::new(Plan::new(1, 2));
    f.start(0, b"GET /bucket/obj HTTP/1.1\r\nHost: cac", 1_000);
    f.wait(1_500 * MS);
    assert_eq!(f.cache.open(), 1, "within the bound");
    f.wait(1_000 * MS);
    assert_eq!(f.cache.open(), 0, "past it");
    assert_eq!(f.peers[0].end, Some(End::Finished), "nothing was answered");
    assert_eq!(f.received(0), b"");
    let counts = f.cache.counts();
    assert_eq!((counts.timed_out(), counts.requests()), (1, 0));
}

#[test]
fn a_connection_that_says_nothing_after_its_answer_is_closed_at_the_bound() {
    let mut f = Front::new(Plan::new(1, 2));
    let _: String = f.put("small", b"hello");
    // It reads more than the answer, and waits.
    f.start(0, &get("small", ""), 100_000);
    f.wait(500 * MS);
    assert_eq!(f.cache.counts().reads(), 1);
    assert_eq!(f.cache.open(), 1, "kept alive");
    f.wait(2_000 * MS);
    assert_eq!(f.cache.open(), 0);
    assert_eq!(f.peers[0].end, Some(End::Finished));
    assert_eq!(f.cache.counts().timed_out(), 1);
}
