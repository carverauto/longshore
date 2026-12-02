// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A write by itself, each operation seen and each completion decided by
//! the test: the body received into a chunk, sent to the origin from that
//! chunk and served from it after, with no copy; `100 Continue` before a
//! body; a client that leaves, or stops, in the middle of its body; and
//! a write the origin has no room for.

use crate::bench::{sizes, Bench, ACCEPT, ADDR, HEAD, RECV};
use crate::fake::FakeIo;
use longshore_common::io::{BufId, Limits, Op};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::{Cache, CacheConfig, Origin};

const PUT: &[u8] = b"PUT /bucket/obj HTTP/1.1\r\nHost: cache.test\r\nContent-Length: 10\r\n\r\n";

/// A cache with one origin and room to relay `relays` calls to it, a
/// connection accepted into slot 0 with its receive in flight.
pub(crate) fn relaying(relays: u32) -> Bench {
    let base = Limits::BASE.with_small_buffer_size(HEAD);
    let fills = FillSizes::new(1, 4);
    let planned = sizes(1)
        .with_fills(fills)
        .with_origins(1, 1, fills.requests() + relays);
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
    )
    .with_requests_max(cfg.origin_requests())
    .with_attempts_max(1);
    let origins = vec![Origin::new("bucket", S3::new(s3))];
    let mut b = Bench {
        io: FakeIo::new(limits),
        cache: Cache::new(cfg, &limits, origins).unwrap().trusting(),
        cfg,
        seen: 0,
        in_flight: Vec::new(),
    };
    assert_eq!(b.cache.listen(&mut b.io, ADDR).unwrap(), ADDR);
    assert!(b.feed(1, ACCEPT, 0));
    let _: Vec<Op> = b.ops();
    b
}

/// The origin answers the next request its client sends with `answer`,
/// on a connection made now or before; the cache is polled to hear of
/// it. The bytes the request was sent as.
pub(crate) fn origin_said(b: &mut Bench, answer: &[u8]) -> Vec<u8> {
    let mut sent = Vec::new();
    loop {
        match origin_op(b) {
            (token, Op::Connect { .. }) => assert!(b.feed_token(token, 0)),
            (token, Op::RecvNow { .. }) => {
                assert!(b.feed_token(token, -longshore_s3_cache::io::EAGAIN));
            }
            (token, Op::Send { buf, off, len, .. } | Op::SendZc { buf, off, len, .. }) => {
                let at = off as usize;
                sent.extend_from_slice(&b.io_buf(buf)[at..at + len as usize]);
                assert!(b.feed_token(token, i32::try_from(len).unwrap()));
            }
            (token, Op::Recv { buf, off, .. }) => {
                let at = off as usize;
                b.io_buf(buf)[at..at + answer.len()].copy_from_slice(answer);
                assert!(b.feed_token(token, i32::try_from(answer.len()).unwrap()));
                break;
            }
            (_, other) => panic!("the origin's client did {other:?}"),
        }
    }
    b.poll(1);
    sent
}

/// The operations in flight that are not the cache's own: its origin's.
fn origin_ops(b: &mut Bench) -> Vec<(u64, Op)> {
    let _: Vec<Op> = b.ops();
    let own = b.cfg.token_base()..b.cfg.token_base() + 2 * 32;
    let theirs = b
        .in_flight
        .iter()
        .filter(|(t, op)| !own.contains(t) && !matches!(op, Op::Timeout { .. }));
    theirs.copied().collect()
}

/// The origin's one operation in flight: its token and what it is.
fn origin_op(b: &mut Bench) -> (u64, Op) {
    let ops = origin_ops(b);
    assert_eq!(ops.len(), 1, "{ops:?}");
    ops[0]
}

/// The origin answers the request its client sent with `answer`: the
/// client's connection is made, its head and body taken whole, and the
/// answer received; the cache is polled to hear of it. The buffers the
/// request was sent from, in order.
fn origin_answers(b: &mut Bench, answer: &[u8]) -> Vec<BufId> {
    let (connect, op) = origin_op(b);
    assert!(matches!(op, Op::Connect { .. }), "{op:?}");
    assert!(b.feed_token(connect, 0));
    origin_answers_again(b, answer)
}

/// As [`origin_answers`], on the connection to the origin made before.
fn origin_answers_again(b: &mut Bench, answer: &[u8]) -> Vec<BufId> {
    let mut sent_from = Vec::new();
    loop {
        match origin_op(b) {
            (token, Op::Send { buf, len, .. } | Op::SendZc { buf, len, .. }) => {
                sent_from.push(buf);
                assert!(b.feed_token(token, i32::try_from(len).unwrap()));
            }
            // A kept connection is looked at first: nothing is waiting.
            (token, Op::RecvNow { .. }) => {
                assert!(b.feed_token(token, -longshore_s3_cache::io::EAGAIN));
            }
            (token, Op::Recv { buf, off, .. }) => {
                let at = off as usize;
                b.io_buf(buf)[at..at + answer.len()].copy_from_slice(answer);
                assert!(b.feed_token(token, i32::try_from(answer.len()).unwrap()));
                break;
            }
            (_, other) => panic!("the origin's client did {other:?}"),
        }
    }
    b.poll(1);
    sent_from
}

#[test]
fn a_body_is_received_sent_and_served_from_one_chunk() {
    let mut b = relaying(1);
    b.deliver(0, PUT);
    let Some(Op::Recv {
        buf: chunk,
        off: 0,
        len: 10,
        ..
    }) = b.flying(0, RECV)
    else {
        panic!("the body is received into a chunk");
    };
    b.deliver(0, b"0123456789");
    assert_eq!(b.cache.counts().relayed(), 0);
    let ok = b"HTTP/1.1 200 OK\r\nETag: \"e\"\r\nContent-Length: 0\r\n\r\n";
    let sent_from = origin_answers(&mut b, ok);
    assert_eq!(
        sent_from.last(),
        Some(&chunk),
        "stored from the chunk: {sent_from:?}"
    );
    assert!(
        !sent_from[..sent_from.len() - 1].contains(&chunk),
        "the head is not"
    );
    let answer = String::from_utf8(b.sent(0)).unwrap();
    assert_eq!(
        answer,
        "HTTP/1.1 200 OK\r\nETag: \"e\"\r\nContent-Length: 0\r\n\r\n"
    );
    // The next read of the key is sent from the very same chunk, once
    // the origin has said what describes the object.
    b.deliver(0, b"GET /bucket/obj HTTP/1.1\r\nHost: cache.test\r\n\r\n");
    let described = b"HTTP/1.1 200 OK\r\nETag: \"e\"\r\nContent-Length: 10\r\n\
        Content-Type: text/plain\r\nx-amz-meta-k: v\r\n\r\n";
    let _: Vec<BufId> = origin_answers_again(&mut b, described);
    let head = String::from_utf8(b.sent(0)).unwrap();
    assert_eq!(
        head,
        "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nAccept-Ranges: bytes\r\nETag: \"e\"\r\n\
         Content-Type: text/plain\r\nx-amz-meta-k: v\r\n\r\n"
    );
    let Some(Op::SendZc {
        buf,
        off: 0,
        len: 10,
        ..
    }) = b.flying(0, 8)
    else {
        panic!("a zero-copy send of the block");
    };
    assert_eq!(buf, chunk);
    assert_eq!(&b.io_buf(buf)[..10], b"0123456789");
    let counts = b.cache.counts();
    assert_eq!((counts.writes_kept(), counts.memory_hits()), (1, 1));
}

#[test]
fn a_client_that_waits_is_told_to_send_its_body() {
    let mut b = relaying(1);
    let head = b"PUT /bucket/obj HTTP/1.1\r\nHost: cache.test\r\nContent-Length: 10\r\nExpect: 100-continue\r\n\r\n";
    b.deliver(0, head);
    assert_eq!(b.sent(0), b"HTTP/1.1 100 Continue\r\n\r\n");
    let Some(Op::Recv {
        off: 0, len: 10, ..
    }) = b.flying(0, RECV)
    else {
        panic!("then the body is received");
    };
    // Part of it comes, and the rest after.
    b.deliver(0, b"01234");
    let Some(Op::Recv { off: 5, len: 5, .. }) = b.flying(0, RECV) else {
        panic!("the rest is received behind it");
    };
    b.deliver(0, b"56789");
    let (_, op) = origin_op(&mut b);
    assert!(
        matches!(op, Op::Connect { .. }),
        "relayed once whole: {op:?}"
    );
}

#[test]
fn a_client_that_leaves_in_its_body_relays_nothing_and_holds_nothing() {
    let mut b = relaying(1);
    b.deliver(0, PUT);
    b.deliver(0, b"012");
    assert!(b.feed(0, RECV, 0), "the client is gone");
    assert!(origin_ops(&mut b).is_empty(), "nothing reached the origin");
    let _: Vec<Op> = b.ops();
    assert!(b.feed(0, crate::bench::CLOSE, 0));
    assert_eq!(b.cache.open(), 0);
    assert_eq!(b.cache.extents().free_count(), 2, "its chunk let go of");
}

#[test]
fn a_body_that_stops_coming_is_closed_at_the_heads_bound() {
    let mut b = relaying(1);
    b.deliver(0, PUT);
    b.poll(1);
    b.poll(1 + longshore_s3_cache::HEAD_NS_DEFAULT - 1);
    assert_eq!(b.cache.counts().timed_out(), 0);
    b.poll(1 + longshore_s3_cache::HEAD_NS_DEFAULT);
    assert_eq!(b.cache.counts().timed_out(), 1);
    assert!(b.feed(0, RECV, -125), "its receive ends with the close");
    assert!(b.feed(0, crate::bench::CLOSE, 0));
    assert_eq!(b.cache.extents().free_count(), 2);
}

#[test]
fn a_write_with_no_room_at_the_origin_is_answered_503_unread() {
    let mut b = relaying(0);
    let answer = b.exchange(0, PUT);
    assert!(
        answer.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
        "{answer}"
    );
    assert!(answer.contains("<Code>SlowDown</Code>"), "{answer}");
    assert!(
        answer.contains("Connection: close\r\n"),
        "the body is not read"
    );
    assert!(origin_ops(&mut b).is_empty());
    assert_eq!(b.cache.extents().free_count(), 2, "no chunk was taken");
}

#[test]
fn a_stop_waits_for_the_origins_answer_and_closes_behind_it() {
    let mut b = relaying(1);
    b.deliver(0, PUT);
    b.deliver(0, b"0123456789");
    b.cache.stop(&mut b.io);
    assert_eq!(b.cache.open(), 1, "the write is at the origin");
    let ok = b"HTTP/1.1 200 OK\r\nETag: \"e\"\r\nContent-Length: 0\r\n\r\n";
    let _: Vec<BufId> = origin_answers(&mut b, ok);
    let answer = String::from_utf8(b.sent(0)).unwrap();
    assert!(answer.contains("Connection: close\r\n"), "{answer}");
    assert_eq!(b.cache.counts().writes_kept(), 1, "kept all the same");
    assert!(b.feed(0, crate::bench::CLOSE, 0));
    assert_eq!(b.cache.open(), 0);
}
