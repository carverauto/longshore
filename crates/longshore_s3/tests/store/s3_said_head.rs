// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What an operation's last answer said, given back whole: its header
//! lines as received and in order, a flag when the head was larger than
//! the room kept for it, and its body where it is (an error document kept
//! beside the head, or in the caller's buffer). Read with allocation
//! forbidden, and kept while the connection serves another request.

#[cfg(test)]
mod common;
use common::*;
use longshore_common::sim::digest::{Digest, Digester};
use longshore_s3::options::Options;
use longshore_s3::report::{Expect, Limit, Put};
use longshore_s3::s3::{SaidBody, SaidHead};

const ONCE: Limit = Limit::new(1, None);
const LEN: u32 = 1000;

/// An answer to a HEAD with lines in an order no store would choose, odd
/// spacing, and a header sent twice.
const ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx-amz-meta-b: 2\r\nContent-Type:  text/plain \r\nx-amz-meta-a: 1\r\nX-Amz-Meta-A:\tagain\r\nETag: \"t\"\r\nx-amz-version-id: v1\r\n\r\n";

/// Its header lines as they should be given back.
const LINES: [(&str, &str); 7] = [
    ("Content-Length", "0"),
    ("x-amz-meta-b", "2"),
    ("Content-Type", "text/plain"),
    ("x-amz-meta-a", "1"),
    ("X-Amz-Meta-A", "again"),
    ("ETag", "\"t\""),
    ("x-amz-version-id", "v1"),
];

#[cfg(test)]
/// Whether `said` gives exactly `lines`, in order. Allocates nothing.
fn gives(said: &SaidHead<'_>, lines: &[(&str, &str)]) -> bool {
    said.headers().count() == lines.len()
        && said
            .headers()
            .zip(lines)
            .all(|((n, v), (name, value))| n == name.as_bytes() && v == value.as_bytes())
}

#[cfg(test)]
/// Ask about `key` once, and wait for the answer.
fn head(w: &mut World, token: u64, key: &str) {
    sealed(|| w.s3.head(&mut w.io, token, key, &Expect::default(), ONCE)).unwrap();
    let _: Done = w.last();
}

#[test]
fn the_answers_header_lines_come_back_as_received_and_in_order() {
    let mut w = world(1, Faults::default(), 1);
    w.server.script(server::Behavior::Raw(ANSWER));
    head(&mut w, 1, "k");
    sealed(|| {
        let said = w.s3.said_head();
        assert_eq!(said.status(), Some(200));
        assert!(said.complete());
        assert_eq!(said.raw(), ANSWER);
        assert!(gives(&said, &LINES));
        assert_eq!(said.header("x-amz-meta-a"), Some(&b"1"[..]));
        assert_eq!(said.header("content-type"), Some(&b"text/plain"[..]));
        assert_eq!(said.body(), SaidBody::Kept(b""));
    });
}

/// The headers a write stored the object with are the ones a later answer
/// about it carries, in the order they were given.
#[test]
fn an_objects_headers_come_back_with_it() {
    let mut w = world(2, Faults::default(), 1);
    w.fill_tx(LEN, 2);
    let given = [
        ("content-type", "a/b"),
        ("x-amz-meta-z", "last letter"),
        ("cache-control", "no-cache"),
        ("x-amz-meta-a", "first letter"),
    ];
    let headers = given
        .iter()
        .fold(Options::new(), |o, (n, v)| o.header(n, v).unwrap());
    let put = Put::default();
    sealed(|| {
        w.s3.put_with(&mut w.io, 1, "o", TX, LEN, &put, &headers, ONCE)
    })
    .unwrap();
    let _: Done = w.last();
    sealed(|| {
        let said = w.s3.said_head();
        assert_eq!(said.status(), Some(200));
        assert!(said.header("etag").is_some(), "a write's answer");
    });
    let expect = Expect::default();
    sealed(|| w.s3.get(&mut w.io, 2, "o", None, &expect, RX, ONCE)).unwrap();
    let _: Done = w.last();
    let said = w.s3.said_head();
    let kept: Vec<(&[u8], &[u8])> = said
        .headers()
        .filter(|(n, _)| given.iter().any(|(g, _)| g.as_bytes() == *n))
        .collect();
    let want: Vec<(&[u8], &[u8])> = given
        .iter()
        .map(|(n, v)| (n.as_bytes(), v.as_bytes()))
        .collect();
    assert_eq!(kept, want);
    assert_eq!(said.body(), SaidBody::InBuffer { len: LEN });
}

#[cfg(test)]
/// A store with `capture` bytes kept of each answer.
fn capturing(seed: u64, capture: u32) -> World {
    let mut w = world(seed, Faults::default(), 1);
    w.s3 = S3::new(s3_config(1, false).with_head_capture(capture));
    w.s3.start(&mut w.io);
    w
}

#[test]
fn a_head_larger_than_the_room_kept_is_said_to_be_cut() {
    let mut w = capturing(3, 100);
    w.server.script(server::Behavior::Raw(ANSWER));
    head(&mut w, 1, "k");
    sealed(|| {
        let said = w.s3.said_head();
        assert_eq!(said.status(), Some(200));
        assert!(!said.complete());
        // Whole lines from the start, as many as fit.
        let raw = said.raw();
        assert!(raw.len() <= 100 && raw.ends_with(b"\r\n"));
        assert_eq!(raw, &ANSWER[..raw.len()]);
        let n = said.headers().count();
        assert!(0 < n && n < LINES.len());
        assert!(gives(&said, &LINES[..n]));
    });
    // A head that fits is whole.
    let mut whole = capturing(4, ANSWER.len() as u32);
    whole.server.script(server::Behavior::Raw(ANSWER));
    head(&mut whole, 1, "k");
    assert!(whole.s3.said_head().complete());
    assert!(gives(&whole.s3.said_head(), &LINES));
}

#[cfg(test)]
/// The error document of the answer `said` gives back, whole: kept beside
/// the head, as long as its `Content-Length` says, naming `code`.
fn kept_document(said: &SaidHead<'_>, code: &str) -> Vec<u8> {
    let SaidBody::Kept(doc) = said.body() else {
        panic!("not kept: {:?}", said.body())
    };
    let length = said.header("content-length").unwrap();
    assert_eq!(length, doc.len().to_string().as_bytes());
    let named = format!("<Code>{code}</Code>");
    assert!(doc.windows(named.len()).any(|w| w == named.as_bytes()));
    doc.to_vec()
}

#[test]
fn an_error_document_is_given_back_whole() {
    let mut w = world(5, Faults::default(), 1);
    w.fill_tx(LEN, 5);
    // Kept beside the head when the operation has no buffer for a body.
    w.server
        .script(server::Behavior::ErrorDocument(403, "AccessDenied"));
    let put = Put::default();
    sealed(|| w.s3.put(&mut w.io, 1, "e", TX, LEN, &put, ONCE)).unwrap();
    let _: Done = w.last();
    let said = w.s3.said_head();
    assert_eq!(said.status(), Some(403));
    assert!(said.complete());
    let doc = kept_document(&said, "AccessDenied");
    assert_eq!(
        w.s3.said().code().unwrap().as_bytes(),
        b"AccessDenied",
        "and its code read"
    );
    // Not kept again when the operation's buffer holds it.
    w.server
        .script(server::Behavior::ErrorDocument(403, "AccessDenied"));
    sealed(|| {
        w.s3.get(&mut w.io, 2, "e", None, &Expect::default(), RX, ONCE)
    })
    .unwrap();
    let _: Done = w.last();
    let len = doc.len() as u32;
    assert_eq!(w.s3.said_head().body(), SaidBody::InBuffer { len });
    assert_eq!(&w.io.buf(RX)[..doc.len()], &doc[..]);
    // An operation that is not `put`, `head` or `get` gives it back too.
    w.server
        .script(server::Behavior::ErrorDocument(404, "NoSuchKey"));
    sealed(|| w.s3.copy(&mut w.io, 3, "nothing", "e2")).unwrap();
    assert_eq!(w.last().outcome(), Outcome::NotFound);
    let _: Vec<u8> = kept_document(&w.s3.said_head(), "NoSuchKey");
}

#[test]
fn a_body_too_large_to_keep_is_said_not_to_be_kept() {
    let mut w = capturing(6, 200);
    w.fill_tx(LEN, 6);
    w.server.script(server::Behavior::StatusWithBody(500, 300));
    let put = Put::default();
    sealed(|| w.s3.put(&mut w.io, 1, "big", TX, LEN, &put, ONCE)).unwrap();
    let _: Done = w.last();
    let said = w.s3.said_head();
    assert_eq!(said.status(), Some(500));
    assert!(said.complete());
    assert_eq!(said.body(), SaidBody::NotKept { len: 300 });
}

#[test]
fn no_answer_says_nothing() {
    let mut w = world(7, Faults::default(), 1);
    w.server.script(server::Behavior::Raw(ANSWER));
    head(&mut w, 1, "k");
    assert_eq!(w.s3.said_head().status(), Some(200));
    w.server.script(server::Behavior::CloseBeforeResponse);
    head(&mut w, 2, "k");
    let said = w.s3.said_head();
    assert_eq!(said.status(), None);
    assert_eq!(said.headers().count(), 0);
    assert_eq!((said.raw(), said.body()), (&b""[..], SaidBody::Kept(b"")));
}

#[cfg(test)]
/// Run for `ms` of virtual time without collecting what finishes.
fn drive(w: &mut World, ms: u64) {
    let until = w.io.now_ns() + ms * MS;
    let World {
        io,
        s3,
        server,
        out,
        ..
    } = w;
    sealed(|| {
        while io.now_ns() < until {
            io.tick(true, out).expect("simulation deadlock");
            while let Some(c) = out.pop() {
                if c.token().get() == HEARTBEAT {
                    s3.tick(io);
                    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                        .unwrap();
                } else if !s3.on_completion(io, c) {
                    assert!(server.on_completion(io, c), "unrouted completion {c:?}");
                }
            }
        }
    })
}

/// An answer is kept when its attempt ends, so the connection may carry
/// another request before the operation is collected.
#[test]
fn an_answer_outlives_its_connection_serving_another() {
    let mut w = world(8, Faults::default(), 1);
    w.fill_tx(LEN, 8);
    for (token, key, who) in [(1, "a", "first"), (2, "b", "second one")] {
        let headers = Options::new().metadata("who", who).unwrap();
        w.s3.store_with(&mut w.io, token, key, TX, LEN, Checksum::None, &headers)
            .unwrap();
        let _: Done = w.last();
    }
    let connects = w.s3.connects();
    let expect = Expect::default();
    w.s3.head(&mut w.io, 3, "a", &expect, ONCE).unwrap();
    drive(&mut w, 50);
    w.s3.head(&mut w.io, 4, "b", &expect, ONCE).unwrap();
    drive(&mut w, 50);
    assert_eq!(
        w.s3.connects(),
        connects,
        "the same connection carried both"
    );
    for (token, who) in [(3, &b"first"[..]), (4, b"second one")] {
        assert_eq!(w.s3.poll().map(Done::token), Some(token));
        assert_eq!(w.s3.said_head().header("x-amz-meta-who"), Some(who));
    }
    assert!(w.s3.poll().is_none());
}

#[cfg(test)]
fn digest(s3: &S3) -> u128 {
    let mut d = Digester::new();
    s3.digest(&mut d);
    d.digest()
}

/// The store's digest covers the headers an operation in progress sends
/// and what the last answers said, so that states differing only there
/// are not merged.
#[test]
fn the_digest_covers_the_headers_sent_and_the_answer_kept() {
    let sending = |value: &str| {
        let mut w = world(9, Faults::default(), 1);
        w.fill_tx(LEN, 9);
        let headers = Options::new().metadata("v", value).unwrap();
        w.s3.store_with(&mut w.io, 1, "k", TX, LEN, Checksum::None, &headers)
            .unwrap();
        digest(&w.s3)
    };
    assert_eq!(sending("1"), sending("1"));
    assert_ne!(sending("1"), sending("2"));

    let answered = |answer: &'static [u8]| {
        let mut w = world(10, Faults::default(), 1);
        w.server.script(server::Behavior::Raw(answer));
        head(&mut w, 1, "k");
        digest(&w.s3)
    };
    const A: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx-amz-meta-v: 1\r\n\r\n";
    const B: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nx-amz-meta-v: 2\r\n\r\n";
    assert_eq!(answered(A), answered(A));
    assert_ne!(answered(A), answered(B));
}
