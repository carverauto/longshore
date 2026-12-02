// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! How a connection ends: by its peer, by a failure, and only once every
//! operation it had in flight has completed.

use crate::bench::{Bench, ACCEPT, CLOSE, GET, RECV, SEND};
use longshore_common::io::Op;

const ECONNRESET: i32 = -104;
const ECANCELED: i32 = -125;

#[test]
fn a_peer_that_finishes_is_closed() {
    for result in [0, ECONNRESET] {
        let mut b = Bench::connected(1);
        assert!(b.feed(0, RECV, result));
        let [Op::Close { sock }] = b.ops()[..] else {
            panic!("a close, and nothing else");
        };
        assert_eq!(sock.get(), 1);
        assert_eq!(b.cache.open(), 1, "until the close completes");
        assert!(b.feed(0, CLOSE, 0));
        assert_eq!((b.cache.open(), b.cache.counts().closed()), (0, 1));
        assert_eq!(b.cache.counts().requests(), 0);
    }
}

#[test]
fn a_peer_that_finishes_inside_a_head_is_closed() {
    let mut b = Bench::connected(1);
    b.deliver(0, &GET[..20]);
    let _: Vec<Op> = b.ops();
    assert!(b.feed(0, RECV, 0));
    assert!(matches!(b.ops()[..], [Op::Close { .. }]));
}

#[test]
fn an_answer_that_cannot_be_sent_closes_the_connection() {
    for result in [0, ECONNRESET] {
        let mut b = Bench::connected(1);
        b.deliver(0, GET);
        let _: Vec<u8> = b.sending(0);
        assert!(b.feed(0, SEND, result));
        assert!(matches!(b.ops()[..], [Op::Close { .. }]));
        assert_eq!(b.cache.counts().refused(), 0, "it was not sent");
    }
}

#[test]
fn an_answer_that_fails_after_a_short_send_closes_the_connection() {
    let mut b = Bench::connected(1);
    b.deliver(0, GET);
    assert!(b.feed(0, SEND, 10));
    let _: Vec<u8> = b.sending(0);
    assert!(b.feed(0, SEND, ECONNRESET));
    assert!(matches!(b.ops()[..], [Op::Close { .. }]));
    assert_eq!(b.cache.counts().refused(), 0);
}

#[test]
fn a_slot_is_free_only_when_all_it_had_in_flight_has_completed() {
    // Closed with its receive in flight: the receive ends with the close,
    // in either order.
    for receive_first in [true, false] {
        let mut b = Bench::connected(1);
        b.cache.stop(&mut b.io);
        let ops = b.ops();
        assert!(
            matches!(ops[..], [Op::Close { .. }, Op::Close { .. }]),
            "{ops:?}"
        );
        let order = if receive_first {
            [RECV, CLOSE]
        } else {
            [CLOSE, RECV]
        };
        let result = |kind| if kind == RECV { ECANCELED } else { 0 };
        assert!(b.feed(0, order[0], result(order[0])));
        assert_eq!((b.cache.open(), b.cache.counts().closed()), (1, 0));
        assert!(b.feed(0, order[1], result(order[1])));
        assert_eq!((b.cache.open(), b.cache.counts().closed()), (0, 1));
        assert_eq!(b.cache.counts().stray(), 0);
    }
}

#[test]
fn a_freed_slot_takes_the_next_connection() {
    let mut b = Bench::connected(1);
    assert!(b.ops().is_empty(), "no slot is free for an accept");
    assert!(b.feed(0, RECV, 0));
    let _: Vec<Op> = b.ops();
    assert!(b.feed(0, CLOSE, 0));
    let [Op::Accept { sock, .. }] = b.ops()[..] else {
        panic!("accepts again, into the slot that came free");
    };
    assert_eq!(sock.get(), 1);
    assert!(b.feed(b.listener(), ACCEPT, 0));
    assert_eq!(b.cache.counts().accepted(), 2);
    // A slot that served a connection starts the next one clean.
    assert_eq!(b.exchange(0, GET), crate::bench::DENIED);
}
