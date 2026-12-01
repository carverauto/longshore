// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The headers that describe an object: the in-tree server keeps every one
//! a PUT sends, as S3 keeps them, and serves them in order with GET and
//! HEAD; it refuses a PUT whose headers it cannot keep whole rather than
//! keep part of them; and a copy takes them from its source, or from its
//! own request when asked to replace them.

#[cfg(test)]
mod common;
use common::*;

/// Room for heads with a few kilobytes of metadata.
const BIG_HEAD: u32 = 8192;

#[cfg(test)]
/// A client and server whose heads hold `BIG_HEAD` bytes.
fn big_world(seed: u64) -> World {
    let mut io = SimIo::new(LIMITS, seed, Faults::default());
    let cfg = server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, CONNS, BUF, 2 << 40)
        .head_max(BIG_HEAD)
        .objects_max(4)
        .build()
        .unwrap();
    let mut server = Server::new(cfg);
    let _: SocketAddr = server.start(&mut io, ADDR).unwrap();
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
        .unwrap();
    World {
        io,
        client: Client::new(client_builder().head_max(BIG_HEAD).build().unwrap()),
        server,
        out: Completions::new(16),
        done: Vec::with_capacity(64),
    }
}

#[cfg(test)]
/// One request with `headers`; its status and the response head's header
/// lines, as `name: value`, in order.
fn exchange(
    w: &mut World,
    method: &str,
    target: &str,
    headers: &[(&str, &[u8])],
    body: Option<u32>,
) -> (u16, Vec<String>) {
    let req = Request::new(method, target, "objects.test", 0, ADDR)
        .with_headers(headers)
        .with_body(body.map(|n| (TX, n)))
        .with_response_buf(Some(RX));
    let n = w.done.len();
    w.client.start(&mut w.io, 900 + n as u64, &req).unwrap();
    w.run_until_done(n + 1);
    let r = w.done[n].result().expect("a response");
    let head = String::from_utf8(w.client.response_head(&mut w.io, r.conn()).to_vec()).unwrap();
    assert!(head.ends_with("\r\n\r\n"), "the head whole: {head:?}");
    let lines = head
        .trim_end()
        .split("\r\n")
        .skip(1)
        .map(str::to_owned)
        .collect();
    (r.status(), lines)
}

#[cfg(test)]
/// Every header an object keeps, as a client sends them.
fn describing() -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = [
        ("Content-Type", "text/plain; charset=utf-8"),
        ("Content-Encoding", "gzip"),
        ("Content-Language", "en-GB"),
        ("Content-Disposition", "attachment; filename=\"a b.txt\""),
        ("Cache-Control", "max-age=60, public"),
        ("Expires", "Thu, 01 Dec 2033 16:00:00 GMT"),
        ("x-amz-storage-class", "STANDARD_IA"),
        ("x-amz-website-redirect-location", "/elsewhere"),
        ("x-amz-object-lock-mode", "GOVERNANCE"),
        (
            "x-amz-object-lock-retain-until-date",
            "2033-01-01T00:00:00Z",
        ),
        ("x-amz-object-lock-legal-hold", "OFF"),
    ]
    .iter()
    .map(|(n, v)| (n.to_string(), v.to_string()))
    .collect();
    for k in 0..40 {
        all.push((format!("x-amz-meta-key{k}"), format!("value {k}")));
    }
    all
}

#[cfg(test)]
fn as_headers(all: &[(String, String)]) -> Vec<(&str, &[u8])> {
    all.iter()
        .map(|(n, v)| (n.as_str(), v.as_bytes()))
        .collect()
}

#[cfg(test)]
/// The lines of `served` that describe the object, in order.
fn described(served: &[String]) -> Vec<String> {
    let ours = [
        "content-length",
        "etag",
        "last-modified",
        "x-amz-request-id",
    ];
    served
        .iter()
        .filter(|l| {
            let name = l.split(':').next().unwrap().to_ascii_lowercase();
            !ours.contains(&name.as_str())
        })
        .cloned()
        .collect()
}

#[test]
fn every_describing_header_is_kept_and_served_in_order() {
    let mut w = big_world(41);
    w.fill_tx(100, 1);
    let all = describing();
    let mut sent = as_headers(&all);
    // Not a describing header: not served back.
    sent.push(("x-amz-acl", b"private"));
    let (stored, _) = exchange(&mut w, "PUT", "/d", &sent, Some(100));
    assert_eq!(stored, 200);
    let want: Vec<String> = all.iter().map(|(n, v)| format!("{n}: {v}")).collect();
    for method in ["GET", "HEAD"] {
        let (status, served) = exchange(&mut w, method, "/d", &[], None);
        assert_eq!(status, 200, "{method}");
        assert_eq!(described(&served), want, "{method}");
    }
}

#[test]
fn headers_that_do_not_fit_are_refused_not_cut() {
    let mut w = big_world(42);
    w.fill_tx(10, 2);
    let value = "v".repeat(100);
    let all: Vec<(String, String)> = (0..40)
        .map(|k| (format!("x-amz-meta-k{k}"), value.clone()))
        .collect();
    let (status, _) = exchange(&mut w, "PUT", "/d", &as_headers(&all), Some(10));
    assert_eq!(status, 400);
    assert!(
        w.io.buf(RX).windows(16).any(|x| x == b"MetadataTooLarge"),
        "the store says why"
    );
    assert_eq!(w.server.object("/d"), None, "nothing stored");
}

#[test]
fn a_copy_is_described_by_its_source_unless_told_to_replace() {
    let mut w = big_world(43);
    w.fill_tx(10, 3);
    let source = [
        ("content-type", &b"a/b"[..]),
        ("x-amz-meta-from", b"source"),
    ];
    assert_eq!(exchange(&mut w, "PUT", "/s", &source, Some(10)).0, 200);
    let copy = [("x-amz-copy-source", &b"/bucket/s"[..])];
    assert_eq!(exchange(&mut w, "PUT", "/kept", &copy, None).0, 200);
    let (_, kept) = exchange(&mut w, "HEAD", "/kept", &[], None);
    assert_eq!(
        described(&kept),
        ["content-type: a/b", "x-amz-meta-from: source"]
    );
    let replace = [
        ("x-amz-copy-source", &b"/bucket/s"[..]),
        ("x-amz-metadata-directive", b"REPLACE"),
        ("content-type", b"c/d"),
        ("x-amz-meta-from", b"request"),
    ];
    assert_eq!(exchange(&mut w, "PUT", "/new", &replace, None).0, 200);
    let (_, replaced) = exchange(&mut w, "HEAD", "/new", &[], None);
    assert_eq!(
        described(&replaced),
        ["content-type: c/d", "x-amz-meta-from: request"]
    );
}
