// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Requests served over TLS as in the clear: a whole object, missed and
//! then hit; ranges; a HEAD; requests pipelined on one connection; a PUT
//! then a hit; a listing; a refusal. Each is run on a stage in the clear
//! and on one over TLS, and every byte a client received over TLS is the
//! byte it received in the clear. Every chunk is let go of after.

use crate::front::{body, call, get, head, split, Plan, BLOCK};
use crate::peer::End;
use crate::rig::{DENIED, MS};
use crate::stage::Stage;
use longshore_s3_cache::Counts;

/// Run `scenario` on a stage of `plan` in the clear and on one over TLS:
/// what each client received, the same both times, and each stage's
/// counts, in the clear first.
pub fn both(plan: Plan, scenario: impl Fn(&mut Stage)) -> (Vec<Vec<u8>>, [Counts; 2]) {
    let mut runs = [false, true].map(|tls| {
        let mut s = Stage::new(plan, tls);
        scenario(&mut s);
        s
    });
    let got: Vec<Vec<u8>> = (0..plan.peers as usize)
        .map(|i| runs[0].received(i))
        .collect();
    for (i, plain) in got.iter().enumerate() {
        let tls = runs[1].received(i);
        assert!(
            tls == *plain,
            "client {i}: {} bytes over TLS, {} in the clear",
            tls.len(),
            plain.len()
        );
    }
    let counts = runs.each_ref().map(|s| s.cache.counts());
    assert_eq!(counts[0].handshakes(), 0);
    assert_eq!(counts[1].tls_failed(), 0);
    (got, counts)
}

/// Client `i` sends `request` and reads `expect` bytes, whole.
pub fn exchange(s: &mut Stage, i: usize, request: &[u8], expect: usize) {
    s.start(i, request, expect);
    s.run(20_000);
    assert_eq!(s.clients[i].end(), Some(End::Whole), "tls {}", s.tls);
}

/// Client `i` sends `request` and reads what comes until the cache has
/// answered and the backend has had a second to deliver it.
pub fn ask(s: &mut Stage, i: usize, request: &[u8]) {
    s.start(i, request, 1 << 20);
    s.wait(1_000_000_000);
}

/// The head of a 200 for an object of `len` bytes at `etag`.
fn ok_head(len: usize, etag: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n"
    )
}

#[test]
fn a_whole_object_missed_then_hit_is_the_same_over_tls() {
    let len = 3 * BLOCK as usize + 100;
    let bytes = body(7, len);
    let (got, counts) = both(Plan::new(2, 8), |s| {
        let etag = s.put("obj", &bytes);
        let want = ok_head(len, &etag).len() + len;
        exchange(s, 0, &get("obj", ""), want);
        exchange(s, 1, &get("obj", ""), want);
        assert!(s.let_go(&["obj"]), "every chunk let go of");
        // The clients left: so do their connections.
        s.wait(100 * MS);
        assert_eq!(s.cache.open(), 0);
    });
    let (head, read) = split(&got[1]);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(read, &bytes[..]);
    assert_eq!(got[0], got[1]);
    assert_eq!(counts[1].handshakes(), 2);
    assert_eq!(counts[0].body_bytes(), counts[1].body_bytes());
    assert_eq!((counts[1].misses(), counts[1].memory_hits()), (4, 4));
}

#[test]
fn ranges_and_a_head_are_the_same_over_tls() {
    let bytes = body(9, 2 * BLOCK as usize + 10);
    let asks = [
        get("obj", "Range: bytes=100-70000\r\n"),
        get("obj", "Range: bytes=-500\r\n"),
        get("obj", "Range: bytes=65530-65545\r\n"),
        head("obj", ""),
    ];
    let (got, _) = both(Plan::new(4, 8), |s| {
        let _: String = s.put("obj", &bytes);
        for (i, request) in asks.iter().enumerate() {
            ask(s, i, request);
        }
        assert!(s.let_go(&["obj"]));
    });
    let (first, part) = split(&got[0]);
    assert!(
        first.starts_with("HTTP/1.1 206 Partial Content\r\n"),
        "{first}"
    );
    assert_eq!(part, &bytes[100..=70_000]);
    assert_eq!(split(&got[1]).1, &bytes[bytes.len() - 500..]);
    assert_eq!(split(&got[2]).1, &bytes[65_530..=65_545]);
    let (only, nothing) = split(&got[3]);
    assert!(only.starts_with("HTTP/1.1 200 OK\r\n"), "{only}");
    assert!(nothing.is_empty());
}

#[test]
fn requests_pipelined_on_one_connection_are_the_same_over_tls() {
    let bytes = body(4, BLOCK as usize + 3);
    let request = [
        get("obj", ""),
        head("obj", ""),
        get("obj", "Range: bytes=10-19\r\n"),
        get("elsewhere/../nothing", ""),
        get("obj", ""),
    ]
    .concat();
    let (got, counts) = both(Plan::new(1, 8), |s| {
        let _: String = s.put("obj", &bytes);
        ask(s, 0, &request);
        assert_eq!(s.cache.open(), 1, "kept alive");
        assert!(s.let_go(&["obj"]));
    });
    assert_eq!(counts[0].requests(), 5);
    assert_eq!(counts[1].requests(), 5);
    assert_eq!(counts[1].handshakes(), 1);
    assert!(got[0].ends_with(&bytes), "the last answer whole");
}

#[test]
fn a_put_then_a_hit_is_the_same_over_tls() {
    let bytes = body(3, 1000);
    let (got, counts) = both(Plan::new(2, 8), |s| {
        ask(s, 0, &call("PUT", "obj", "", &bytes));
        assert_eq!(
            s.server.object("/obj"),
            Some(&bytes[..]),
            "stored at the origin"
        );
        ask(s, 1, &get("obj", ""));
        assert!(s.let_go(&["obj"]));
    });
    assert!(got[0].starts_with(b"HTTP/1.1 200 OK\r\n"));
    assert!(got[1].ends_with(&bytes));
    for c in counts {
        assert_eq!((c.writes_kept(), c.memory_hits(), c.misses()), (1, 1, 0));
    }
}

#[test]
fn a_put_of_a_whole_block_pipelined_with_its_get_is_the_same_over_tls() {
    let bytes = body(5, BLOCK as usize);
    let request = [call("PUT", "big", "", &bytes), get("big", "")].concat();
    let (got, counts) = both(Plan::new(1, 8), |s| {
        ask(s, 0, &request);
        assert_eq!(s.server.object("/big"), Some(&bytes[..]));
        assert!(s.let_go(&["big"]));
    });
    assert!(got[0].ends_with(&bytes));
    assert_eq!(counts[1].memory_hits(), 1);
}

#[test]
fn a_listing_is_the_same_over_tls() {
    let request = b"GET /bucket/?list-type=2&prefix=logs%2F HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    let (got, counts) = both(Plan::new(1, 8), |s| {
        let _: String = s.put("logs/1", &body(1, 300));
        let _: String = s.put("logs/2", &body(2, 70_000));
        ask(s, 0, request);
        assert!(s.let_go(&["logs/1", "logs/2"]));
    });
    let (head, doc) = split(&got[0]);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(doc.ends_with(b"</ListBucketResult>"));
    assert_eq!(counts[1].listed(), 2);
}

#[test]
fn a_refusal_is_the_same_over_tls() {
    let request = b"GET /elsewhere/key HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    let (got, counts) = both(Plan::new(1, 2), |s| {
        exchange(
            s,
            0,
            &[&request[..], &request[..]].concat(),
            2 * DENIED.len(),
        );
    });
    assert_eq!(got[0], [DENIED.as_bytes(), DENIED.as_bytes()].concat());
    assert_eq!(counts[1].refused(), 2);
}
