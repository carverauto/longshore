// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reads through the cache from the origin behind it: a whole object, a
//! range of each kind, the conditions, a HEAD, and requests one after
//! another on a connection; each first as a miss and then as a hit, and
//! every answer read off the wire.

use crate::front::{body, get, head, split, Front, Plan, BLOCK};
use crate::peer::End;

/// The answer client `i` received, as head and body.
fn answer(f: &mut Front, i: usize) -> (String, Vec<u8>) {
    let got = f.received(i);
    let (head, body) = split(&got);
    (head, body.to_vec())
}

/// A front of `peers` clients, an object `obj` of `len` bytes at the
/// origin: its bytes and ETag.
fn front(peers: u32, len: usize) -> (Front, Vec<u8>, String) {
    let mut f = Front::new(Plan::new(peers, 8));
    let bytes = body(7, len);
    let etag = f.put("obj", &bytes);
    (f, bytes, etag)
}

/// Client `i` sends `request` and reads `expect` bytes; the answer.
fn exchange(f: &mut Front, i: usize, request: &[u8], expect: usize) -> (String, Vec<u8>) {
    f.start(i, request, expect);
    f.run(5_000);
    assert_eq!(f.peers[i].end, Some(End::Whole), "{:?}", f.peers[i]);
    answer(f, i)
}

/// The head of a 206 of bytes `first..=last` of an object of `size`
/// bytes at `etag`.
fn part_head((first, last, size): (usize, usize, usize), etag: &str) -> String {
    format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n\
         Content-Range: bytes {first}-{last}/{size}\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n",
        last - first + 1
    )
}

/// The head of a 200 for an object of `len` bytes at
/// `etag`.
fn ok_head(len: usize, etag: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n"
    )
}

/// Every key the tests here put.
const KEYS: [&str; 8] = [
    "obj", "big", "three", "hot", "slow", "cut", "missing", "small",
];

#[test]
fn a_whole_object_is_fetched_once_and_then_served_from_memory() {
    let (mut f, bytes, etag) = front(2, 1000);
    let want = ok_head(1000, &etag);
    let (got_head, got) = exchange(&mut f, 0, &get("obj", ""), want.len() + 1000);
    assert_eq!(got_head, want);
    assert_eq!(got, bytes);
    let counts = f.cache.counts();
    assert_eq!((counts.misses(), counts.memory_hits()), (1, 0));
    assert_eq!(f.server.requests(), 2, "a HEAD and one GET");
    let (again, hit) = exchange(&mut f, 1, &get("obj", ""), want.len() + 1000);
    assert_eq!((again, hit), (want, bytes));
    let after = f.cache.counts();
    assert_eq!((after.misses(), after.memory_hits()), (1, 1));
    assert_eq!(f.server.requests(), 2, "nothing more of the origin");
    assert_eq!((after.reads(), after.body_bytes()), (2, 2000));
    assert!(f.let_go(&KEYS));
}

#[test]
fn a_range_is_answered_206_with_its_bytes() {
    let (mut f, bytes, etag) = front(1, 1000);
    let request = get("obj", "Range: bytes=100-199\r\n");
    let want = part_head((100, 199, 1000), &etag);
    let (got_head, got) = exchange(&mut f, 0, &request, want.len() + 100);
    assert_eq!(got_head, want);
    assert_eq!(got, &bytes[100..200]);
}

#[test]
fn a_suffix_and_an_open_range_are_the_last_bytes() {
    let len = 2 * BLOCK as usize + 300;
    let (mut f, bytes, etag) = front(2, len);
    for (i, range, from) in [(0, "-500", len - 500), (1, "131000-", 131_000)] {
        let request = get("obj", &format!("Range: bytes={range}\r\n"));
        let want = part_head((from, len - 1, len), &etag);
        let (got_head, got) = exchange(&mut f, i, &request, want.len() + len - from);
        assert_eq!(got_head, want);
        assert_eq!(got, &bytes[from..], "{range}");
    }
}

#[test]
fn a_range_past_the_end_is_answered_416() {
    let (mut f, _, _) = front(1, 1000);
    f.start(0, &get("obj", "Range: bytes=1000-\r\n"), 10_000);
    f.run(5_000);
    let (got_head, got) = answer(&mut f, 0);
    assert!(got_head.starts_with("HTTP/1.1 416 "), "{got_head}");
    assert!(
        got_head.contains("Content-Range: bytes */1000\r\n"),
        "{got_head}"
    );
    assert!(String::from_utf8(got)
        .unwrap()
        .contains("<Code>InvalidRange</Code>"));
    assert_eq!(f.cache.counts().misses(), 0, "no block was needed");
}

#[test]
fn conditions_are_weighed_against_the_etag_the_cache_holds() {
    let (mut f, bytes, etag) = front(4, 500);
    let cases = [
        (format!("If-Match: {etag}\r\n"), "200", 500),
        ("If-Match: \"other\"\r\n".to_string(), "412", 0),
        (format!("If-None-Match: {etag}\r\n"), "304", 0),
        ("If-None-Match: \"other\"\r\n".to_string(), "200", 500),
    ];
    for (i, (condition, _, _)) in cases.iter().enumerate() {
        f.start(i, &get("obj", condition), 100_000);
    }
    f.steps(500);
    for (i, (condition, status, len)) in cases.iter().enumerate() {
        let (got_head, got) = answer(&mut f, i);
        assert!(
            got_head.starts_with(&format!("HTTP/1.1 {status} ")),
            "{condition}: {got_head}"
        );
        if *len > 0 {
            assert_eq!(got, bytes, "{condition}");
        }
        if *status == "304" {
            assert!(got.is_empty() && got_head.contains(&etag), "{got_head}");
        }
    }
}

#[test]
fn a_head_says_the_length_and_sends_no_body() {
    let (mut f, _, etag) = front(1, 777);
    let want = ok_head(777, &etag);
    let (got_head, got) = exchange(&mut f, 0, &head("obj", ""), want.len());
    assert_eq!((got_head, got.len()), (want, 0));
    assert_eq!(f.cache.counts().misses(), 0, "no block was fetched");
    assert_eq!(f.server.requests(), 1, "only the HEAD the cache sent");
}

#[test]
fn two_requests_on_one_connection_are_answered_in_order() {
    let (mut f, bytes, etag) = front(1, 300);
    let both = [get("obj", "Range: bytes=0-9\r\n"), get("obj", "")].concat();
    let first = part_head((0, 9, 300), &etag);
    let second = ok_head(300, &etag);
    let total = first.len() + 10 + second.len() + 300;
    f.start(0, &both, total);
    f.run(5_000);
    let want = [first.as_bytes(), &bytes[..10], second.as_bytes(), &bytes].concat();
    assert_eq!(f.received(0), want);
    assert_eq!(f.cache.counts().reads(), 2);
}

#[test]
fn an_object_gone_from_the_origin_is_answered_404() {
    let (mut f, _, _) = front(1, 10);
    f.start(0, &get("missing", ""), 10_000);
    f.run(5_000);
    let (got_head, got) = answer(&mut f, 0);
    assert!(got_head.starts_with("HTTP/1.1 404 "), "{got_head}");
    assert!(String::from_utf8(got)
        .unwrap()
        .contains("<Code>NoSuchKey</Code>"));
    assert_eq!(f.cache.store().paths(), 0, "nothing is known of it");
}

#[test]
fn a_call_the_cache_has_no_name_for_is_sent_on_whole() {
    let (mut f, _, _) = front(1, 10);
    let acl = b"GET /bucket/obj?acl HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    f.start(0, acl, 10_000);
    f.steps(100);
    let (got_head, doc) = answer(&mut f, 0);
    // The origin's answer to it, whatever it is: this one has no object.
    assert!(
        got_head.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "{got_head}"
    );
    assert!(String::from_utf8(doc)
        .unwrap()
        .contains("<Code>NoSuchKey</Code>"));
    assert_eq!(f.server.requests(), 1);
}
