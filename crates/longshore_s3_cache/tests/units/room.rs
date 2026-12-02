// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A backend with no room: what the cache could not submit waits, and goes
//! out from the next poll that finds room.

use crate::bench::{Bench, ACCEPT, ADDR, CLOSE, DENIED, GET, RECV, SEND};
use longshore_common::io::Op;

#[test]
fn an_accept_that_found_no_room_goes_out_from_a_poll() {
    let mut b = Bench::new(1);
    b.io.room = Some(0);
    assert_eq!(b.cache.listen(&mut b.io, ADDR).unwrap(), ADDR);
    b.poll(0);
    assert!(b.ops().is_empty());
    b.io.room = None;
    b.poll(0);
    assert!(matches!(b.ops()[..], [Op::Accept { .. }]));
    b.poll(0);
    assert!(b.ops().is_empty(), "one accept, not one a poll");
}

#[test]
fn a_receive_that_found_no_room_goes_out_from_a_poll() {
    let mut b = Bench::listening(1);
    b.io.room = Some(0);
    assert!(b.feed(1, ACCEPT, 0));
    assert_eq!(b.cache.open(), 1);
    assert!(!b.cache.at_rest(), "its receive is owed");
    b.poll(0);
    assert!(b.ops().is_empty());
    b.io.room = Some(1);
    b.poll(0);
    assert!(matches!(b.ops()[..], [Op::Recv { off: 0, .. }]));
    assert!(b.cache.at_rest());
    b.io.room = None;
    b.poll(0);
    assert!(b.ops().is_empty(), "submitted once");
    assert_eq!(b.exchange(0, GET), DENIED);
}

#[test]
fn an_answer_that_found_no_room_goes_out_from_a_poll() {
    let mut b = Bench::connected(1);
    b.io.room = Some(0);
    b.deliver(0, GET);
    assert!(b.ops().is_empty());
    assert!(!b.cache.at_rest());
    b.io.room = None;
    b.poll(0);
    assert_eq!(b.sending(0), DENIED.as_bytes());
    // And the rest of one taken short, when that found none.
    b.io.room = Some(0);
    assert!(b.feed(0, SEND, 100));
    assert!(b.ops().is_empty());
    b.io.room = None;
    b.poll(0);
    assert_eq!(b.sent(0), &DENIED.as_bytes()[100..]);
    assert_eq!(b.cache.counts().refused(), 1);
}

#[test]
fn a_close_that_found_no_room_goes_out_from_a_poll() {
    let mut b = Bench::connected(1);
    b.io.room = Some(0);
    assert!(b.feed(0, RECV, 0));
    assert!(b.ops().is_empty());
    assert_eq!(b.cache.open(), 1, "not closed while its close waits");
    b.io.room = None;
    b.poll(0);
    assert!(matches!(b.ops()[..], [Op::Close { .. }]));
    b.poll(0);
    assert!(b.ops().is_empty());
    assert!(b.feed(0, CLOSE, 0));
    assert_eq!((b.cache.open(), b.cache.counts().closed()), (0, 1));
}

#[test]
fn a_close_waiting_for_room_does_not_free_the_slot_when_the_receive_ends() {
    let mut b = Bench::connected(1);
    b.io.room = Some(0);
    b.cache.stop(&mut b.io);
    assert!(b.ops().is_empty());
    // The receive ends by itself while both closes still wait.
    assert!(b.feed(0, RECV, 0));
    assert_eq!(b.cache.open(), 1);
    assert!(b.cache.next_event().is_none());
    b.io.room = None;
    b.poll(0);
    let ops = b.ops();
    assert!(
        matches!(ops[..], [Op::Close { .. }, Op::Close { .. }]),
        "{ops:?}"
    );
}
