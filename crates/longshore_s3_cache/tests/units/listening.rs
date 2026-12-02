// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Listening and accepting: one accept in flight, into a free slot, and a
//! wait that doubles after each one that fails.

use crate::bench::{Bench, ACCEPT, ADDR, CLOSE, GET, RECV};
use longshore_common::io::Op;
use std::io::ErrorKind;

const EMFILE: i32 = -24;
const MS: u64 = 1_000_000;

#[test]
fn listening_starts_one_accept_into_the_first_slot() {
    let mut b = Bench::new(3);
    assert_eq!(b.cache.listen(&mut b.io, ADDR).unwrap(), ADDR);
    let [Op::Accept { listener, sock }] = b.ops()[..] else {
        panic!("one accept");
    };
    assert_eq!((listener.get(), sock.get()), (0, 1));
    assert_eq!(b.io.submitted[0].0.get(), b.token(3, ACCEPT));
    assert_eq!(b.cache.open(), 0, "a slot kept for an accept is not open");
    assert!(b.cache.at_rest());
    b.audit();
}

#[test]
fn a_cache_listens_once() {
    let mut b = Bench::listening(1);
    let again = b.cache.listen(&mut b.io, ADDR).unwrap_err();
    assert_eq!(again.kind(), ErrorKind::AddrInUse);
    assert!(b.ops().is_empty());
}

#[test]
fn a_listen_the_backend_refuses_can_be_tried_again() {
    let mut b = Bench::new(1);
    b.io.listen_error = Some(ErrorKind::PermissionDenied);
    let refused = b.cache.listen(&mut b.io, ADDR).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::PermissionDenied);
    assert!(b.ops().is_empty(), "nothing is accepted on no listener");
    b.io.listen_error = None;
    assert_eq!(b.cache.listen(&mut b.io, ADDR).unwrap(), ADDR);
    assert_eq!(b.ops().len(), 1);
}

#[test]
fn each_accepted_connection_is_read_and_the_next_awaited() {
    let mut b = Bench::listening(2);
    assert!(b.feed(2, ACCEPT, 0));
    let [Op::Recv { sock, off: 0, .. }, Op::Accept { sock: next, .. }] = b.ops()[..] else {
        panic!("a receive on the new connection, then the next accept");
    };
    assert_eq!((sock.get(), next.get()), (1, 2));
    assert_eq!((b.cache.open(), b.cache.counts().accepted()), (1, 1));
    assert!(b.feed(2, ACCEPT, 0));
    let ops = b.ops();
    assert!(
        matches!(ops[..], [Op::Recv { .. }]),
        "no slot is left: {ops:?}"
    );
    assert_eq!((b.cache.open(), b.cache.counts().accepted()), (2, 2));
    // Both serve, each from its own buffers.
    b.deliver(0, GET);
    b.deliver(1, &GET[..5]);
    assert_eq!(b.sent(0), crate::bench::DENIED.as_bytes());
    b.deliver(1, &GET[5..]);
    assert_eq!(b.sent(1), crate::bench::DENIED.as_bytes());
}

#[test]
fn a_failed_accept_waits_before_the_next_and_longer_each_time() {
    let mut b = Bench::listening(1);
    let mut now = 5 * MS;
    // 1 ms, then twice as long each time, up to a second.
    for wait_ms in [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1000, 1000] {
        assert!(b.feed(1, ACCEPT, EMFILE));
        assert!(b.ops().is_empty(), "no accept at once");
        assert_eq!(b.cache.open(), 0);
        // The wait starts at the first poll after the failure.
        b.poll(now);
        b.poll(now + wait_ms * MS - 1);
        assert!(b.ops().is_empty(), "not before {wait_ms} ms");
        b.poll(now + wait_ms * MS);
        assert!(
            matches!(b.ops()[..], [Op::Accept { .. }]),
            "after {wait_ms} ms"
        );
        now += 2_000 * MS;
    }
    assert_eq!(b.cache.counts().accept_failed(), 12);
    assert_eq!(b.cache.counts().accepted(), 0);
}

#[test]
fn an_accept_that_works_resets_the_wait() {
    let mut b = Bench::listening(2);
    for _ in 0..3 {
        assert!(b.feed(2, ACCEPT, EMFILE));
        b.poll(0);
        b.poll(1_000 * MS);
        assert_eq!(b.ops().len(), 1);
    }
    assert!(b.feed(2, ACCEPT, 0));
    let _: Vec<Op> = b.ops();
    assert!(b.feed(2, ACCEPT, EMFILE));
    b.poll(0);
    b.poll(MS - 1);
    assert!(b.ops().is_empty());
    b.poll(MS);
    assert_eq!(b.ops().len(), 1, "one millisecond again");
}

#[test]
fn a_wait_that_starts_at_time_zero_is_still_a_wait() {
    let mut b = Bench::listening(1);
    assert!(b.feed(1, ACCEPT, EMFILE));
    b.poll(0);
    b.poll(0);
    assert!(b.ops().is_empty());
    b.poll(MS);
    assert_eq!(b.ops().len(), 1);
}

#[test]
fn a_poll_with_nothing_to_do_submits_nothing() {
    let mut b = Bench::connected(2);
    for now in [0, MS, 10_000 * MS] {
        b.poll(now);
    }
    assert!(b.ops().is_empty());
    assert_eq!(b.cache.counts().accept_failed(), 0);
}

#[test]
fn a_slot_freed_during_the_wait_does_not_cut_it_short() {
    let mut b = Bench::connected(2);
    assert!(b.feed(2, ACCEPT, EMFILE));
    b.poll(0);
    assert!(b.feed(0, RECV, 0));
    let _: Vec<Op> = b.ops();
    assert!(b.feed(0, CLOSE, 0));
    assert!(b.ops().is_empty(), "still waiting");
    b.poll(MS);
    assert!(matches!(b.ops()[..], [Op::Accept { .. }]));
}
