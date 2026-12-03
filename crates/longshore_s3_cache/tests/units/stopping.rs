// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Stopping: the listener closed, answers in flight finished, everything
//! else closed, and the program told once.

use crate::bench::{Bench, ACCEPT, ADDR, CLOSE, DENIED, GET, RECV};
use longshore_common::io::{Op, Wake};
use longshore_s3_cache::{Event, Stopper};
use std::io::ErrorKind;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

const EBADF: i32 = -9;
const ECANCELED: i32 = -125;

#[test]
fn a_cache_that_never_listened_stops_at_once() {
    let mut b = Bench::new(2);
    assert!(!b.cache.stopping());
    assert!(b.cache.next_event().is_none());
    b.cache.stop(&mut b.io);
    assert!(b.cache.stopping());
    assert!(b.ops().is_empty());
    assert_eq!(b.cache.next_event(), Some(Event::Stopped));
    assert_eq!(b.cache.next_event(), None, "told once");
    b.audit();
    let refused = b.cache.listen(&mut b.io, ADDR).unwrap_err();
    assert_eq!(
        refused.kind(),
        ErrorKind::AddrInUse,
        "a stopped cache does not listen"
    );
}

#[test]
fn stopping_closes_the_listener_and_ends_its_accept() {
    let mut b = Bench::listening(1);
    b.cache.stop(&mut b.io);
    let [Op::Close { sock }] = b.ops()[..] else {
        panic!("the listener's close");
    };
    assert_eq!(sock.get(), 0);
    assert_eq!(b.io.submitted[1].0.get(), b.token(1, CLOSE));
    // Its two completions, in either order.
    assert!(b.cache.next_event().is_none());
    assert!(b.feed(1, CLOSE, 0));
    assert!(b.cache.next_event().is_none(), "the accept has not ended");
    assert!(b.feed(1, ACCEPT, EBADF));
    assert_eq!(b.cache.next_event(), Some(Event::Stopped));
    assert_eq!(
        b.cache.counts().accept_failed(),
        0,
        "an accept ended by the stop"
    );
    assert!(b.ops().is_empty(), "no accept after the stop");
    b.poll(1 << 40);
    assert!(b.ops().is_empty());
    assert_eq!(b.cache.next_event(), None);
}

#[test]
fn stopping_is_reported_when_the_accept_ends_before_the_listeners_close() {
    let mut b = Bench::listening(1);
    b.cache.stop(&mut b.io);
    assert!(b.feed(1, ACCEPT, ECANCELED));
    assert!(
        b.cache.next_event().is_none(),
        "the listener is not closed yet"
    );
    assert!(b.feed(1, CLOSE, 0));
    assert_eq!(b.cache.next_event(), Some(Event::Stopped));
}

#[test]
fn a_stop_closes_idle_connections_and_lets_an_answer_finish() {
    let mut b = Bench::listening(3);
    assert!(b.feed(3, ACCEPT, 0));
    assert!(b.feed(3, ACCEPT, 0));
    b.deliver(1, GET);
    let _: Vec<Op> = b.ops();
    // Slot 0 reads a head; slot 1 sends an answer; slot 2 awaits an accept.
    b.cache.stop(&mut b.io);
    let ops = b.ops();
    let [Op::Close { sock: listener }, Op::Close { sock: idle }] = ops[..] else {
        panic!("the listener and the idle connection: {ops:?}");
    };
    assert_eq!((listener.get(), idle.get()), (0, 1));
    assert!(b.feed(0, RECV, ECANCELED));
    assert!(b.feed(0, CLOSE, 0));
    assert!(b.feed(3, CLOSE, 0));
    assert!(b.feed(3, ACCEPT, EBADF));
    assert!(
        b.cache.next_event().is_none(),
        "an answer is still being sent"
    );
    // The answer was written before the stop: it goes out as it is, and
    // the connection closes behind it.
    assert_eq!(b.sent(1), DENIED.as_bytes());
    assert!(matches!(b.ops()[..], [Op::Close { .. }]));
    assert!(b.cache.next_event().is_none());
    assert!(b.feed(1, CLOSE, 0));
    assert_eq!(b.cache.next_event(), Some(Event::Stopped));
    assert_eq!(b.cache.counts().closed(), 2);
}

#[test]
fn a_request_read_after_the_stop_is_answered_and_closed() {
    let mut b = Bench::connected(1);
    let both = [GET, GET].concat();
    b.deliver(0, &both);
    b.cache.stop(&mut b.io);
    let _: Vec<Op> = b.ops();
    assert_eq!(b.sent(0), DENIED.as_bytes());
    // The second request, already received, is not answered: the
    // connection closes behind the answer that was in flight.
    assert!(matches!(b.ops()[..], [Op::Close { .. }]));
    assert_eq!(b.cache.counts().requests(), 1);
}

#[test]
fn a_connection_accepted_as_the_listener_closes_is_closed_unserved() {
    let mut b = Bench::listening(1);
    b.cache.stop(&mut b.io);
    let _: Vec<Op> = b.ops();
    // The accept won the race against the close.
    assert!(b.feed(1, ACCEPT, 0));
    let [Op::Close { sock }] = b.ops()[..] else {
        panic!("closed at once, never read");
    };
    assert_eq!(sock.get(), 1);
    assert_eq!(b.cache.counts().accepted(), 1);
    assert!(b.feed(1, CLOSE, 0));
    assert!(b.cache.next_event().is_none());
    assert!(b.feed(0, CLOSE, 0));
    assert_eq!(b.cache.next_event(), Some(Event::Stopped));
    assert_eq!(b.cache.counts().closed(), 1);
}

#[test]
fn stopping_twice_is_stopping_once() {
    let mut b = Bench::connected(2);
    b.cache.stop(&mut b.io);
    let first = b.ops().len();
    assert_eq!(first, 2, "the listener and the connection");
    b.cache.stop(&mut b.io);
    b.poll(0);
    assert!(b.ops().is_empty());
}

#[test]
fn a_listeners_close_that_found_no_room_goes_out_from_a_poll() {
    let mut b = Bench::listening(1);
    b.io.room = Some(0);
    b.cache.stop(&mut b.io);
    assert!(b.ops().is_empty());
    // A completion for the close that never went out is not the close's.
    assert!(b.feed(1, CLOSE, 0));
    assert_eq!(b.cache.counts().stray(), 1);
    assert!(b.feed(1, ACCEPT, EBADF));
    assert!(b.cache.next_event().is_none(), "the listener is still open");
    b.io.room = None;
    b.poll(0);
    assert!(matches!(b.ops()[..], [Op::Close { .. }]));
    b.poll(0);
    assert!(b.ops().is_empty(), "once");
    assert!(b.feed(1, CLOSE, 0));
    assert_eq!(b.cache.next_event(), Some(Event::Stopped));
}

/// A waker that counts.
struct Counting(AtomicU32);

impl Wake for Counting {
    fn wake(&self) {
        let _: u32 = self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn the_first_pull_of_a_stopper_wakes_the_backend_once() {
    let woken = Arc::new(Counting(AtomicU32::new(0)));
    let stopper = Stopper::new(Some(woken.clone()));
    let other = stopper.clone();
    assert!(!stopper.asked() && !other.asked());
    assert_eq!(woken.0.load(Ordering::SeqCst), 0);
    assert!(other.stop(), "the first to ask");
    assert!(stopper.asked() && other.asked());
    assert_eq!(woken.0.load(Ordering::SeqCst), 1);
    assert!(!stopper.stop(), "not the first");
    assert!(!other.stop());
    assert_eq!(woken.0.load(Ordering::SeqCst), 1, "woken once");
    // Without a waker a stop is only the flag.
    let quiet = Stopper::new(None);
    assert!(quiet.stop() && quiet.asked() && !quiet.stop());
}

#[test]
fn a_cache_stops_at_the_poll_after_its_stopper_is_pulled() {
    let stopper = Stopper::new(None);
    let mut b = Bench::connected(1);
    b.cache = Bench::new(1).cache.with_stopper(&stopper);
    assert_eq!(b.cache.listen(&mut b.io, ADDR).unwrap(), ADDR);
    let _: Vec<Op> = b.ops();
    b.poll(0);
    assert!(!b.cache.stopping() && b.ops().is_empty(), "nobody asked");
    assert!(stopper.stop());
    assert!(!b.cache.stopping(), "not before it polls");
    b.poll(0);
    assert!(b.cache.stopping());
    assert!(
        matches!(b.ops()[..], [Op::Close { .. }]),
        "the listener closes"
    );
    b.poll(0);
    assert!(b.ops().is_empty(), "stopped once");
}

#[test]
fn a_cache_with_no_stopper_heeds_none() {
    let stopper = Stopper::new(None);
    let mut b = Bench::listening(1);
    assert!(stopper.stop());
    b.poll(0);
    assert!(!b.cache.stopping());
    assert!(b.ops().is_empty());
}
