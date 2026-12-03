// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A store short of chunks: a read whose first piece finds none, and a
//! PUT whose body has nowhere to land, wait for one, and are answered
//! whole once one frees within the answer's bound; past it, as when none
//! can free, they are refused `503 SlowDown`, and nothing is left held.
//! The test holds every chunk itself, as sends of cached blocks, or
//! writes of victims to disk, would: holds the cache's books know of no
//! one for, so they are checked once the test has let go.

use crate::front::{body, call, get, split, Front, Plan};
use crate::rig::MS;
use crate::writes::{ok_head, STORED};
use longshore_common::io::Io;
use longshore_s3_cache::io::extents::Extent;
use longshore_s3_cache::store::Path;

/// The answer's bound here.
const BOUND: u64 = 2_000 * MS;
const LEN: usize = 300;

/// A front of one client keeping everything `immutable`, with `k` at
/// the origin.
fn front() -> (Front, String) {
    let mut plan = Plan::new(1, 8);
    plan.modes = Some("0: immutable\n");
    plan.answer_ns = BOUND;
    let mut f = Front::new(plan);
    let etag = f.put("k", &body(1, LEN));
    (f, etag)
}

/// Every chunk of the store, each a block of a path of its own, held
/// once more, as a read of it would hold it while it is sent.
fn hold_all(f: &mut Front) -> Vec<Extent> {
    let (store, x) = f.cache.store_mut();
    let mut held = Vec::new();
    for n in 0..8u8 {
        let key = [b'w', b'0' + n];
        let path = Path::new(0, &key);
        let version = store.learn(x, path, (b"\"w\"", 1), 1).expect("learned");
        let chunk = store.take(x).expect("a chunk");
        store.insert(x, path, (version, 0), chunk).expect("kept");
        let _: bool = store.release(x, chunk);
        held.push(store.find(x, version, 0).expect("cached"));
    }
    assert_eq!(x.free_count(), 0);
    held
}

/// Let go of `chunks`: the books agree from here on.
fn release(f: &mut Front, chunks: Vec<Extent>) {
    let (store, x) = f.cache.store_mut();
    for chunk in chunks {
        let _: bool = store.release(x, chunk);
    }
    f.broken = None;
    assert_eq!(f.cache.audit(), Ok(()));
}

/// Step until `ns` more of the backend's time have passed, the books
/// not checked: the test holds chunks.
fn pass(f: &mut Front, ns: u64) {
    let until = f.io.now_ns() + ns;
    while f.io.now_ns() < until {
        f.step();
    }
}

/// Client 0's whole answer, once it is done.
fn answered(f: &mut Front) -> (String, Vec<u8>) {
    f.run(200_000);
    let got = f.received(0);
    let (head, rest) = split(&got);
    (head, rest.to_vec())
}

#[test]
fn a_read_short_of_a_chunk_waits_for_one_and_is_answered_whole() {
    let (mut f, etag) = front();
    let held = hold_all(&mut f);
    f.start(0, &get("k", ""), ok_head(LEN, &etag).len() + LEN);
    pass(&mut f, BOUND / 2);
    assert!(f.peers[0].end.is_none(), "it waits");
    assert!(f.cache.store().counts().uncached() > 0);
    release(&mut f, held);
    let (head, got) = answered(&mut f);
    assert_eq!((head, got), (ok_head(LEN, &etag), body(1, LEN)));
}

#[test]
fn a_read_short_of_a_chunk_past_the_bound_is_refused() {
    let (mut f, _) = front();
    let held = hold_all(&mut f);
    f.start(0, &get("k", ""), 1 << 20);
    pass(&mut f, BOUND + 100 * MS);
    let got = f.received(0);
    let head = split(&got).0;
    assert!(head.starts_with("HTTP/1.1 503 "), "{head}");
    assert!(got.windows(8).any(|w| w == b"SlowDown"), "{head}");
    release(&mut f, held);
    assert!(f.cache.at_rest(), "nothing owed");
}

#[test]
fn a_put_short_of_a_chunk_waits_for_one_and_is_stored() {
    let (mut f, _) = front();
    let held = hold_all(&mut f);
    let new = body(2, LEN);
    f.start(0, &call("PUT", "k", "", &new), STORED);
    pass(&mut f, BOUND / 2);
    assert!(f.peers[0].end.is_none(), "it waits, its body in the socket");
    assert_eq!(f.server.object("/k"), Some(&body(1, LEN)[..]));
    release(&mut f, held);
    let (head, _) = answered(&mut f);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(f.server.object("/k"), Some(&new[..]));
    assert_eq!(f.cache.counts().requests(), 1, "one request, read again");
}

#[test]
fn a_put_short_of_a_chunk_past_the_bound_is_refused_and_stores_nothing() {
    let (mut f, _) = front();
    let held = hold_all(&mut f);
    f.start(0, &call("PUT", "k", "", &body(2, LEN)), 1 << 20);
    pass(&mut f, BOUND + 100 * MS);
    let got = f.received(0);
    let head = split(&got).0;
    assert!(head.starts_with("HTTP/1.1 503 "), "{head}");
    assert_eq!(f.server.object("/k"), Some(&body(1, LEN)[..]));
    release(&mut f, held);
    assert!(f.cache.at_rest(), "nothing owed");
}
