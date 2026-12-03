// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A hit, its body's pieces sent one by one with zero-copy sends, with
//! each completion decided by the test: the first and the last of a
//! send apart, a send taken short before and after its last completion,
//! a send that fails, a close while a send waits for its last
//! completion, and a send that finds no room.

use crate::bench::{sizes, Bench, ACCEPT, ADDR, HEAD, RECV, SEND};
use crate::fake::FakeIo;
use longshore_common::io::{Io, Limits, Op};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::store::{Path, BLOCK_MIN};
use longshore_s3_cache::{Cache, CacheConfig, Origin};

/// The first piece's send, and the second's.
const PART0: u64 = 8;
const PART1: u64 = 9;
const ETAG: &str = "\"etag\"";
/// The bytes of a block, as a completion says them.
const WHOLE: i32 = 65_536;
/// An object of a block and a hundred bytes: two pieces.
const LEN: usize = BLOCK_MIN as usize + 100;
const HIT: &[u8] = b"GET /bucket/obj HTTP/1.1\r\nHost: cache.test\r\n\r\n";

/// A cache with an origin it never asks, the object in its store, and a
/// connection accepted into slot 0 with its receive in flight.
fn served() -> Bench {
    let base = Limits::BASE.with_small_buffer_size(HEAD);
    let planned = sizes(1)
        .with_fills(FillSizes::new(1, 4))
        .with_origins(1, 1, 1);
    let (limits, cfg) = CacheConfig::plan(base, planned).expect("a plan");
    let http = cfg.origin_client(&limits, 0).unwrap().build().unwrap();
    let credentials = Credentials::new("AKIDEXAMPLE", "secret").unwrap();
    let addr = "192.0.2.80:80".parse().unwrap();
    let host = "bucket.objects.test".into();
    let s3 = Config::new(
        Vendor::S3,
        host,
        "r".into(),
        credentials,
        http,
        Endpoint::Fixed(addr),
    );
    let origins = vec![Origin::new("bucket", S3::new(s3.with_requests_max(1)))];
    let mut b = Bench {
        io: FakeIo::new(limits),
        cache: Cache::new(cfg, &limits, origins).unwrap().trusting(),
        cfg,
        seen: 0,
        in_flight: Vec::new(),
    };
    let (store, x) = b.cache.store_mut();
    let path = Path::new(0, b"obj");
    let version = store
        .learn(x, path, (ETAG.as_bytes(), LEN as u64), 0)
        .unwrap();
    // Described as the origin described it: nothing is served without.
    let described: [(&[u8], &[u8]); 0] = [];
    assert!(store.describe(path, version, described));
    for n in 0..2 {
        let chunk = store.take(x).unwrap();
        b.io.buf(chunk.buf()).fill(n as u8 + 1);
        store.insert(x, path, (version, n), chunk).unwrap();
        let _: bool = store.release(x, chunk);
    }
    assert_eq!(b.cache.listen(&mut b.io, ADDR).unwrap(), ADDR);
    assert!(b.feed(1, ACCEPT, 0));
    let _: Vec<Op> = b.ops();
    b
}

/// The request delivered and its head sent whole: the first piece's
/// send, then in flight.
fn head_sent(b: &mut Bench) -> Op {
    b.deliver(0, HIT);
    let head = b.sent(0);
    assert!(head.starts_with(b"HTTP/1.1 200 OK\r\n"));
    b.flying(0, PART0).expect("the first piece is sent")
}

#[test]
fn a_piece_goes_out_from_its_chunk_and_lets_go_at_its_last_completion() {
    let mut b = served();
    let first = head_sent(&mut b);
    let Op::SendZc { off, len, .. } = first else {
        panic!("{first:?}");
    };
    assert_eq!((off, len), (0, BLOCK_MIN));
    assert_eq!(b.cache.counts().memory_hits(), 2, "both pieces held");
    let token = b.token(0, PART0);
    // Its bytes taken: the second piece follows at once.
    assert!(b.feed_more(token, WHOLE, true));
    let Some(Op::SendZc { len: rest, .. }) = b.flying(0, PART1) else {
        panic!("the second piece is sent");
    };
    assert_eq!(rest, 100);
    assert!(b.feed_more(b.token(0, PART1), 100, true));
    assert!(
        !b.cache.at_rest(),
        "both sends wait for their last completions"
    );
    assert!(b.flying(0, RECV).is_none(), "the next head waits for them");
    // Last completions in either order.
    assert!(b.feed_more(b.token(0, PART1), 100, false));
    assert!(b.flying(0, RECV).is_none());
    assert!(b.feed_more(token, WHOLE, false));
    assert!(b.flying(0, RECV).is_some(), "the answer is done");
    assert_eq!(b.cache.counts().reads(), 1);
    assert_eq!(b.cache.counts().body_bytes(), LEN as u64);
}

#[test]
fn a_piece_taken_short_sends_the_rest_once_its_send_is_over() {
    let mut b = served();
    let _: Op = head_sent(&mut b);
    let token = b.token(0, PART0);
    // Short, with its last completion to come: nothing more until then.
    assert!(b.feed_more(token, 1000, true));
    assert!(b.flying(0, PART1).is_none(), "the next waits its turn");
    assert!(b.ops().is_empty());
    assert!(b.feed_more(token, 1000, false));
    let Some(Op::SendZc { off, len, .. }) = b.flying(0, PART0) else {
        panic!("the rest is sent");
    };
    assert_eq!(
        (off, len),
        (1000, BLOCK_MIN - 1000),
        "the rest, and only the rest"
    );
    // Short again, with one completion only: the rest at once.
    assert!(b.feed_more(token, 24, false));
    let Some(Op::SendZc { off: further, .. }) = b.flying(0, PART0) else {
        panic!("the rest again");
    };
    assert_eq!(further, 1024);
}

#[test]
fn a_piece_whose_send_fails_closes_the_connection_and_lets_go() {
    let mut b = served();
    let _: Op = head_sent(&mut b);
    assert_eq!(
        b.cache.extents().free_count(),
        0,
        "held by store and pieces"
    );
    assert!(b.feed_more(b.token(0, PART0), -104, false));
    let ops = b.ops();
    assert!(matches!(ops[..], [Op::Close { .. }]), "{ops:?}");
    assert!(b.feed(0, 2, 0));
    assert_eq!((b.cache.open(), b.cache.counts().cut()), (0, 1));
    assert_eq!(b.cache.counts().reads(), 0);
}

#[test]
fn a_close_waits_for_the_last_completion_of_a_piece_in_flight() {
    let mut b = served();
    let _: Op = head_sent(&mut b);
    let token = b.token(0, PART0);
    assert!(b.feed_more(token, WHOLE, true));
    // The second piece's send fails: the connection closes while the
    // first's still reads its chunk.
    assert!(b.feed_more(b.token(0, PART1), -32, false));
    assert!(matches!(b.ops()[..], [Op::Close { .. }]));
    assert!(b.feed(0, 2, 0));
    assert_eq!(b.cache.open(), 1, "the slot waits for the first send");
    assert!(b.feed_more(token, WHOLE, false));
    assert_eq!(b.cache.open(), 0);
}

#[test]
fn a_piece_that_finds_no_room_is_sent_from_a_poll() {
    let mut b = served();
    b.deliver(0, HIT);
    b.io.room = Some(0);
    let head = b.sending(0);
    assert!(b.feed(0, SEND, i32::try_from(head.len()).unwrap()));
    assert!(b.flying(0, PART0).is_none(), "no room");
    b.io.room = None;
    b.poll(1);
    assert!(b.flying(0, PART0).is_some());
}

#[test]
fn a_send_that_completes_nothing_within_the_bound_closes_the_connection() {
    let mut b = served();
    let _: Op = head_sent(&mut b);
    let bound = longshore_s3_cache::ANSWER_NS_DEFAULT;
    b.poll(1);
    b.poll(bound);
    assert!(b.ops().iter().all(|op| !matches!(op, Op::Close { .. })));
    b.poll(bound + 1);
    assert!(matches!(b.ops()[..], [Op::Close { .. }]));
    assert_eq!(b.cache.counts().timed_out(), 1);
}

#[test]
fn the_caches_timer_runs_while_a_connection_is_open_and_not_after() {
    let mut b = served();
    assert_eq!(b.timing(), 0, "submitted by a poll");
    b.poll(1);
    b.poll(2);
    assert_eq!(b.timing(), 1, "one in flight at a time");
    let timer = b.token(1, 4);
    assert!(b.feed_token(timer, 0));
    b.poll(3);
    assert_eq!(b.timing(), 2, "again while the connection is open");
    // The connection ends: the timer is not submitted again.
    b.deliver(0, &[]);
    assert!(b.feed(0, 2, 0));
    assert_eq!(b.cache.open(), 0);
    assert!(b.feed_token(timer, 0));
    b.poll(4);
    assert_eq!(b.timing(), 2);
}
