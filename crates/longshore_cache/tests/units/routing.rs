// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Which completions are the cache's, and what it does with one that
//! answers to nothing it has in flight.

use crate::bench::{Bench, ACCEPT, CLOSE, GET, HEAD, RECV, SEND};
use longshore_cache::CacheSizes;
use longshore_common::io::{Limits, Op};

#[test]
fn only_tokens_of_its_range_are_the_caches() {
    let base = Limits::BASE.with_small_buffer_size(HEAD);
    let mut b = Bench::over(base, CacheSizes::new(2).with_token_base(1000));
    // Two connections and the listener: 24 tokens from 1000.
    for (token, mine) in [
        (999, false),
        (1000, true),
        (1023, true),
        (1024, false),
        (0, false),
    ] {
        assert_eq!(b.feed_token(token, 0), mine, "token {token}");
    }
    assert_eq!(
        b.cache.counts().stray(),
        2,
        "its own, with nothing in flight"
    );
    assert!(b.ops().is_empty(), "a stray completion starts nothing");
}

#[test]
fn a_completion_with_nothing_in_flight_is_counted_and_changes_nothing() {
    let mut b = Bench::connected(2);
    let mut stray = 0;
    // Slot 0 has only its receive in flight; slot 1 is kept for the accept.
    for (slot, kind) in [
        (0, SEND),
        (0, CLOSE),
        (0, 5),
        (1, RECV),
        (1, SEND),
        (1, CLOSE),
    ] {
        assert!(b.feed(slot, kind, 7));
        stray += 1;
        assert_eq!(b.cache.counts().stray(), stray, "slot {slot} kind {kind}");
    }
    // The listener has only its accept in flight.
    for kind in [RECV, SEND, CLOSE, 7] {
        assert!(b.feed(b.listener(), kind, 0));
        stray += 1;
        assert_eq!(b.cache.counts().stray(), stray, "listener kind {kind}");
    }
    assert!(b.ops().is_empty());
    assert_eq!((b.cache.open(), b.cache.counts().closed()), (1, 0));
    // Nothing was disturbed: the connection still serves.
    assert_eq!(b.exchange(0, GET), crate::bench::BUSY);
}

#[test]
fn an_accept_completion_with_no_accept_in_flight_is_stray() {
    let mut b = Bench::connected(1);
    // The one slot is taken: no accept is in flight.
    assert!(b.feed(b.listener(), ACCEPT, 0));
    assert_eq!(b.cache.counts().stray(), 1);
    assert_eq!(b.cache.counts().accepted(), 1);
    assert!(b.ops().is_empty());
}

#[test]
fn a_completion_of_one_kind_is_not_taken_for_another() {
    let mut b = Bench::connected(1);
    b.deliver(0, GET);
    // The answer is being sent: a receive's completion answers to nothing.
    assert!(b.feed(0, RECV, 30));
    assert_eq!(b.cache.counts().stray(), 1);
    assert_eq!(b.sent(0), crate::bench::BUSY.as_bytes());
    assert!(matches!(b.ops()[..], [Op::Recv { off: 0, .. }]));
}

#[test]
fn a_completion_for_an_operation_that_only_waits_for_room_is_stray() {
    // The receive of a new connection found no room: it is wanted, not in
    // flight, so nothing can have completed it.
    let mut b = Bench::listening(1);
    b.io.room = Some(0);
    assert!(b.feed(1, ACCEPT, 0));
    assert!(b.feed(0, RECV, 5));
    assert_eq!(b.cache.counts().stray(), 1);
    assert!(
        b.cache.live_spans().all(|(_, from, to)| from == to),
        "no byte counted as received"
    );
    // Its receive still goes out, into the start of its buffer.
    b.io.room = None;
    b.poll(0);
    assert!(matches!(
        b.ops()[..],
        [Op::Recv {
            off: 0,
            len: HEAD,
            ..
        }]
    ));
    assert_eq!(b.exchange(0, GET), crate::bench::BUSY);
    assert_eq!(b.cache.counts().stray(), 1);
}
