// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a model checker is told of a cache: its digest, the buffers a
//! digest of the simulator leaves out, and the bytes taken in their place.

use crate::bench::{Bench, ACCEPT, DENIED, GET, RECV, SEND};
use longshore_common::io::{BufId, Op};
use longshore_common::sim::digest::{Digest, Digester};
use longshore_s3_cache::Stopper;

fn digest(b: &Bench) -> u128 {
    let mut d = Digester::new();
    b.cache.digest(&mut d);
    d.digest()
}

/// The buffers connection `slot` receives into and answers from.
fn bufs(b: &mut Bench, slot: u32) -> (BufId, BufId) {
    let first = b.cfg_first_small();
    (
        BufId::new(first + 2 * slot),
        BufId::new(first + 2 * slot + 1),
    )
}

#[test]
fn every_buffer_of_the_cache_is_left_out_of_the_simulators_digest() {
    let mut b = Bench::connected(3);
    let first = b.cfg_first_small();
    let mut all: Vec<BufId> = (first..first + 6).map(BufId::new).collect();
    // And the chunks of its store.
    let chunks = b.cache.store().config().memory();
    all.extend((0..chunks).map(|n| b.io.limits.aligned(n)));
    assert_eq!(b.cache.dead_buffers().collect::<Vec<_>>(), all);
    // Whatever the slots are doing.
    b.deliver(0, GET);
    assert_eq!(b.cache.dead_buffers().collect::<Vec<_>>(), all);
}

#[test]
fn the_bytes_a_cache_will_read_again_are_named_exactly() {
    let mut b = Bench::listening(2);
    assert_eq!(b.cache.live_spans().count(), 0, "no connection, no bytes");
    assert!(b.feed(2, ACCEPT, 0));
    let (rx, tx) = bufs(&mut b, 0);
    let spans = |of: &Bench| of.cache.live_spans().collect::<Vec<_>>();
    assert_eq!(spans(&b), [(rx, 0, 0), (tx, 0, 0)], "a head not begun");
    b.deliver(0, &GET[..10]);
    assert_eq!(spans(&b), [(rx, 0, 10), (tx, 0, 0)], "ten bytes of a head");
    // The rest of the head, and 17 bytes of the next behind it.
    let rest = [&GET[10..], &GET[..17]].concat();
    b.deliver(0, &rest);
    let len = DENIED.len() as u32;
    assert_eq!(
        spans(&b),
        [(rx, 0, GET.len() as u32 + 17), (tx, 0, len)],
        "an answer, its request, and what waits"
    );
    assert!(b.feed(0, SEND, 40));
    assert_eq!(
        spans(&b),
        [(rx, 0, GET.len() as u32 + 17), (tx, 40, len)],
        "what is left to send"
    );
    // A slot that closes reads nothing again.
    assert!(b.feed(0, SEND, -104));
    assert_eq!(spans(&b), [], "closing");
    // A second connection has its own.
    assert!(b.feed(2, ACCEPT, 0));
    let (rx1, tx1) = bufs(&mut b, 1);
    assert_eq!(spans(&b), [(rx1, 0, 0), (tx1, 0, 0)]);
    assert_ne!((rx, tx), (rx1, tx1));
}

#[test]
fn caches_that_went_the_same_way_have_one_digest() {
    let run = || {
        let mut b = Bench::connected(2);
        b.deliver(0, &GET[..9]);
        b
    };
    assert_eq!(digest(&run()), digest(&run()));
}

#[test]
fn everything_that_changes_what_a_cache_does_next_changes_its_digest() {
    let mut seen = Vec::new();
    let mut note = |what: &str, b: &Bench| {
        let d = digest(b);
        assert!(!seen.contains(&d), "{what} left the digest as it was");
        seen.push(d);
    };
    let mut b = Bench::new(2);
    note("as built", &b);
    b = Bench::listening(2);
    note("listening, an accept in flight", &b);
    assert!(b.feed(2, ACCEPT, 0));
    note("a connection", &b);
    b.deliver(0, &GET[..9]);
    note("part of a head", &b);
    b.deliver(0, &GET[9..]);
    note("an answer being sent", &b);
    assert!(b.feed(0, SEND, 40));
    note("an answer partly sent", &b);
    b.io.room = Some(0);
    assert!(b.feed(0, SEND, 5));
    note("a send waiting for room", &b);
    b.io.room = None;
    b.cache.stop(&mut b.io);
    note("stopping", &b);
    let _: Vec<Op> = b.ops();
    assert!(b.feed(2, ACCEPT, -9));
    note("the accept ended", &b);
    // A count is not what the cache does next: a completion that answers
    // to nothing is counted, and leaves the digest as it was.
    let before = digest(&b);
    assert!(b.feed(1, RECV, 0));
    assert_eq!(b.cache.counts().stray(), 1);
    assert_eq!(digest(&b), before);
}

#[test]
fn a_stop_asked_and_not_yet_seen_is_in_the_digest() {
    let stopper = Stopper::new(None);
    let mut b = Bench::new(1);
    b.cache = Bench::new(1).cache.with_stopper(&stopper);
    let before = digest(&b);
    assert!(stopper.stop());
    let asked = digest(&b);
    assert_ne!(before, asked, "the next poll will stop");
    b.poll(0);
    assert_ne!(asked, digest(&b), "stopped, and the program not told yet");
    assert!(b.cache.next_event().is_some());
    let told = digest(&b);
    assert!(told != asked && told != before, "told");
}
