// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A connection's requests: heads that arrive whole, in pieces and several
//! at once, each answered exactly once.

use crate::bench::{denied_closing, Bench, BAD, CLOSE, DENIED, DENIED_BODY, GET, HEAD, RECV, SEND};
use longshore_common::io::Op;

/// The one operation submitted since the last look.
fn one(b: &mut Bench) -> Op {
    let ops = b.ops();
    assert_eq!(ops.len(), 1, "{ops:?}");
    ops[0]
}

#[test]
fn a_connection_reads_a_head_answers_it_and_reads_the_next() {
    let mut b = Bench::connected(2);
    let Some(Op::Recv { off, len, .. }) = b.flying(0, RECV) else {
        panic!("a receive in flight");
    };
    assert_eq!((off, len), (0, HEAD), "into the whole buffer");
    b.deliver(0, GET);
    assert_eq!(b.cache.counts().requests(), 1);
    assert!(!b.cache.at_rest(), "an answer is owed");
    assert_eq!(b.sending(0), DENIED.as_bytes());
    assert_eq!(b.cache.counts().refused(), 0, "not sent yet");
    assert_eq!(b.sent(0), DENIED.as_bytes());
    assert_eq!(b.cache.counts().refused(), 1);
    assert!(b.cache.at_rest());
    let Op::Recv {
        off: next,
        len: room,
        ..
    } = one(&mut b)
    else {
        panic!("the next head is read");
    };
    assert_eq!((next, room), (0, HEAD));
    assert_eq!(b.exchange(0, GET), DENIED);
    assert_eq!(
        (b.cache.counts().requests(), b.cache.counts().refused()),
        (2, 2)
    );
    assert_eq!(b.io.clock_reads(), 0, "the cache reads no clock");
}

#[test]
fn a_head_in_pieces_is_read_on_until_it_is_whole() {
    let mut b = Bench::connected(1);
    b.deliver(0, &GET[..10]);
    let Op::Recv { off, len, .. } = one(&mut b) else {
        panic!("reads on");
    };
    assert_eq!((off, len), (10, HEAD - 10), "behind what it has");
    assert_eq!(b.cache.counts().requests(), 0);
    assert!(b.cache.at_rest(), "nothing is owed for half a head");
    b.deliver(0, &GET[10..GET.len() - 1]);
    let Op::Recv { off: nearly, .. } = one(&mut b) else {
        panic!("reads on");
    };
    assert_eq!(nearly as usize, GET.len() - 1);
    b.deliver(0, &GET[GET.len() - 1..]);
    assert_eq!(b.sent(0), DENIED.as_bytes());
    assert_eq!(b.cache.counts().requests(), 1);
}

#[test]
fn an_answer_taken_short_is_sent_on_from_where_it_stopped() {
    let mut b = Bench::connected(1);
    b.deliver(0, GET);
    let whole = b.sending(0);
    assert!(b.feed(0, SEND, 40));
    assert_eq!(b.cache.counts().refused(), 0, "not whole yet");
    assert_eq!(b.sending(0), &whole[40..], "the rest, and only the rest");
    assert!(b.feed(0, SEND, i32::try_from(whole.len()).unwrap() - 41));
    assert_eq!(b.sending(0), &whole[whole.len() - 1..]);
    assert!(b.feed(0, SEND, 1));
    assert_eq!(b.cache.counts().refused(), 1);
    assert!(matches!(one(&mut b), Op::Recv { off: 0, .. }));
}

#[test]
fn two_requests_received_at_once_are_answered_one_after_the_other() {
    let mut b = Bench::connected(1);
    let both = [GET, GET].concat();
    b.deliver(0, &both);
    assert_eq!(b.cache.counts().requests(), 1, "the second waits its turn");
    assert_eq!(b.sent(0), DENIED.as_bytes());
    // The second is answered without another receive.
    assert_eq!(b.cache.counts().requests(), 2);
    assert_eq!(b.sent(0), DENIED.as_bytes());
    assert_eq!(b.cache.counts().refused(), 2);
    assert!(matches!(one(&mut b), Op::Recv { off: 0, .. }));
}

#[test]
fn part_of_the_next_request_is_kept_and_read_on() {
    let mut b = Bench::connected(1);
    let split = 17;
    let bytes = [GET, &GET[..split]].concat();
    b.deliver(0, &bytes);
    assert_eq!(b.sent(0), DENIED.as_bytes());
    let Op::Recv { buf, off, len, .. } = one(&mut b) else {
        panic!("reads the rest of the second");
    };
    assert_eq!((off as usize, len as usize), (split, HEAD as usize - split));
    assert_eq!(&b.io_buf(buf)[..split], &GET[..split], "moved to the start");
    b.deliver(0, &GET[split..]);
    assert_eq!(b.sent(0), DENIED.as_bytes());
    assert_eq!(b.cache.counts().requests(), 2);
}

#[test]
fn a_request_with_a_body_is_answered_and_its_connection_closed() {
    for body in [
        "Content-Length: 5\r\n",
        "Content-Length: 1\r\n",
        "Transfer-Encoding: chunked\r\n",
    ] {
        let mut b = Bench::connected(1);
        let request = format!("PUT /k HTTP/1.1\r\nHost: h\r\n{body}\r\nhello");
        assert_eq!(
            b.exchange(0, request.as_bytes()),
            denied_closing(),
            "{body}"
        );
        assert!(
            matches!(one(&mut b), Op::Close { .. }),
            "the body is not read"
        );
        assert_eq!(b.cache.counts().requests(), 1);
    }
    // A body of no bytes is no body.
    let mut b = Bench::connected(1);
    let request = b"PUT /k HTTP/1.1\r\nHost: h\r\nContent-Length: 0\r\n\r\n";
    assert_eq!(b.exchange(0, request), DENIED);
    assert!(matches!(one(&mut b), Op::Recv { off: 0, .. }));
}

#[test]
fn a_request_that_asks_to_close_is_closed_after_its_answer() {
    let mut b = Bench::connected(1);
    let request = [&b"GET /k HTTP/1.1\r\nConnection: close\r\n\r\n"[..], GET].concat();
    assert_eq!(b.exchange(0, &request), denied_closing());
    let Op::Close { sock } = one(&mut b) else {
        panic!("closes, whatever came behind the request");
    };
    assert_eq!(sock.get(), 1);
    assert_eq!((b.cache.open(), b.cache.counts().closed()), (1, 0));
    assert!(!b.cache.at_rest(), "closing");
    assert!(b.feed(0, CLOSE, 0));
    assert_eq!((b.cache.open(), b.cache.counts().closed()), (0, 1));
    assert_eq!(
        b.cache.counts().requests(),
        1,
        "the one behind was not read"
    );
}

#[test]
fn a_head_that_does_not_end_within_the_buffer_is_refused() {
    let mut b = Bench::connected(1);
    let long = vec![b'a'; HEAD as usize - 1];
    b.deliver(0, &long);
    let Op::Recv { off, len, .. } = one(&mut b) else {
        panic!("one byte of room is left");
    };
    assert_eq!((off, len), (HEAD - 1, 1));
    b.deliver(0, b"a");
    assert_eq!(b.sent(0), BAD.as_bytes());
    assert_eq!(
        (b.cache.counts().bad(), b.cache.counts().requests()),
        (1, 0)
    );
    assert_eq!(b.cache.counts().refused(), 0);
    assert!(matches!(one(&mut b), Op::Close { .. }));
}

#[test]
fn a_bad_request_is_counted_when_its_answer_is_sent() {
    let mut b = Bench::connected(1);
    b.deliver(0, b"nonsense\r\n\r\n");
    assert_eq!(b.cache.counts().bad(), 0);
    assert_eq!(b.sent(0), BAD.as_bytes());
    assert_eq!((b.cache.counts().bad(), b.cache.counts().refused()), (1, 0));
}

#[test]
fn each_of_two_requests_received_at_once_gets_its_own_answer() {
    // The second differs from the first: a `HEAD`, whose answer has no body.
    let mut b = Bench::connected(1);
    let head: &[u8] = b"HEAD /other HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    b.deliver(0, &[GET, head].concat());
    assert_eq!(b.sent(0), DENIED.as_bytes());
    assert_eq!(b.sent(0), &DENIED.as_bytes()[..DENIED.len() - DENIED_BODY]);
    // And the other way round, with only part of the second.
    let mut other = Bench::connected(1);
    other.deliver(0, &[head, &GET[..20]].concat());
    assert_eq!(
        other.sent(0),
        &DENIED.as_bytes()[..DENIED.len() - DENIED_BODY]
    );
    let Op::Recv { buf, off, .. } = one(&mut other) else {
        panic!("reads the rest of the second");
    };
    assert_eq!(off, 20);
    assert_eq!(
        &other.io_buf(buf)[..20],
        &GET[..20],
        "the second, moved to the start"
    );
    other.deliver(0, &GET[20..]);
    assert_eq!(other.sent(0), DENIED.as_bytes());
}
