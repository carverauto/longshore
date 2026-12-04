// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache with a key table: what a signed request is served, and what
//! is refused before anything of the object is looked up.

use crate::front::{body, get, split, Front, Plan, REGION};
use crate::rig::{client, limits, origin, Rig, ORIGIN_ADDR};
use longshore_common::io::Io;
use longshore_common::sim::{Faults, SimIo};
use longshore_s3::sigv4::{authorization, Request, Scope, UNSIGNED_PAYLOAD};
use longshore_s3::time::amz_date;
use longshore_s3_cache::{Cache, Origin};

const READER: (&str, &str) = ("AKIDREADER", "secret-of-the-reader/0123456789+abcdefghij");
const NARROW: (&str, &str) = ("AKIDNARROW", "secret-of-the-narrow-one/0123456789+abcd");
const WRITER: (&str, &str) = ("AKIDWRITER", "secret-of-the-writer/0123456789+abcdefghij");
const FILE: &[u8] = b"AKIDREADER secret-of-the-reader/0123456789+abcdefghij 0:r:\n\
AKIDNARROW secret-of-the-narrow-one/0123456789+abcd 0:r:tables/\n\
AKIDWRITER secret-of-the-writer/0123456789+abcdefghij 0:rw:uploads/\n";

/// A GET of `/bucket/{key}` signed by `(id, secret)` at `secs`.
fn signed(key: &str, (id, secret): (&str, &str), secs: u64) -> Vec<u8> {
    let date = amz_date(secs);
    let date_text = core::str::from_utf8(&date).unwrap();
    let headers = [
        ("host", "cache.test"),
        ("x-amz-date", date_text),
        ("x-amz-content-sha256", UNSIGNED_PAYLOAD),
    ];
    let path = format!("/bucket/{key}");
    let req = Request::new("GET", &path, &[], &headers, UNSIGNED_PAYLOAD);
    let mut out = [0u8; 1024];
    let scope = Scope::new(id, secret, REGION, "s3", &date);
    let n = authorization(&req, &scope, &mut out).unwrap();
    let auth = core::str::from_utf8(&out[..n]).unwrap();
    format!(
        "GET {path} HTTP/1.1\r\nHost: cache.test\r\nx-amz-date: {date_text}\r\n\
         x-amz-content-sha256: {UNSIGNED_PAYLOAD}\r\nAuthorization: {auth}\r\n\r\n"
    )
    .into_bytes()
}

/// A front with the key table, and objects `obj` and `tables/t`.
fn front(peers: u32) -> (Front, Vec<u8>) {
    let mut plan = Plan::new(peers, 4);
    plan.keys = Some(FILE);
    let mut f = Front::new(plan);
    let bytes = body(3, 200);
    let _: String = f.put("obj", &bytes);
    let _: String = f.put("tables/t", &bytes);
    (f, bytes)
}

/// The status line client `i` was answered with.
fn status(f: &mut Front, i: usize) -> String {
    let got = f.received(i);
    let (head, _) = split(&got);
    head.lines().next().unwrap_or_default().to_string()
}

#[test]
fn a_request_signed_by_a_key_allowed_to_read_is_served() {
    let (mut f, bytes) = front(2);
    let now = f.io.unix_secs();
    f.start(0, &signed("obj", READER, now), 10_000);
    f.start(1, &signed("tables/t", NARROW, now), 10_000);
    f.wait(1_000_000_000);
    for i in 0..2 {
        assert_eq!(status(&mut f, i), "HTTP/1.1 200 OK", "client {i}");
        assert_eq!(split(&f.received(i)).1, bytes, "client {i}");
    }
}

#[test]
fn what_is_not_signed_well_or_not_allowed_is_refused_403_unlooked_at() {
    let (mut f, _) = front(4);
    let now = f.io.unix_secs();
    let forged = (READER.0, "not-the-secret-of-the-reader/0123456789+ab");
    let requests = [
        get("obj", ""),
        signed("obj", forged, now),
        signed("obj", NARROW, now),
        signed("obj", READER, now - 20 * 60),
    ];
    for (i, request) in requests.iter().enumerate() {
        f.start(i, request, 10_000);
    }
    f.wait(1_000_000_000);
    for i in 0..4 {
        assert_eq!(status(&mut f, i), "HTTP/1.1 403 Forbidden", "request {i}");
    }
    assert_eq!(f.server.requests(), 0, "nothing was looked up");
    assert_eq!(f.cache.store().paths(), 0);
}

#[test]
fn a_key_outside_its_prefixes_is_refused_whether_or_not_the_object_is_cached() {
    let (mut f, _) = front(2);
    let now = f.io.unix_secs();
    f.start(0, &signed("obj", READER, now), 10_000);
    f.wait(1_000_000_000);
    assert_eq!(status(&mut f, 0), "HTTP/1.1 200 OK");
    f.start(1, &signed("obj", NARROW, now), 10_000);
    f.wait(1_000_000_000);
    assert_eq!(status(&mut f, 1), "HTTP/1.1 403 Forbidden");
}

#[test]
fn a_presigned_request_is_refused_501() {
    let (mut f, _) = front(1);
    let presigned =
        b"GET /bucket/obj?X-Amz-Credential=AKIDREADER%2F20261201&X-Amz-Signature=00 HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    f.start(0, presigned, 10_000);
    f.wait(1_000_000_000);
    assert_eq!(status(&mut f, 0), "HTTP/1.1 501 Not Implemented");
}

#[test]
fn a_cache_given_no_key_table_refuses_every_request() {
    let (limits, config) = limits(1, 1);
    let io = SimIo::new(limits, 1, Faults::NONE);
    let s3 = origin((&limits, &config), 0, client, ORIGIN_ADDR);
    let cache = Cache::new(config, &limits, vec![Origin::new("bucket", s3)]).unwrap();
    let mut rig = Rig::build(io, cache, 1);
    let now = rig.io.unix_secs();
    rig.start(0, &signed("obj", READER, now), 10_000);
    for _ in 0..100 {
        assert!(rig.step());
    }
    let got = rig.received(0);
    assert!(got.starts_with(b"HTTP/1.1 403 Forbidden\r\n"), "{got:?}");
    assert_eq!(rig.cache.store().paths(), 0);
}

/// A call of `method` on `/bucket/{target}`, its query `query` in the
/// canonical order and encoding, with `body`, signed by `(id, secret)`
/// at `secs`.
fn signed_call(
    (method, target, query): (&str, &str, &[(&str, &str)]),
    (id, secret): (&str, &str),
    secs: u64,
    body: &[u8],
) -> Vec<u8> {
    let date = amz_date(secs);
    let date_text = core::str::from_utf8(&date).unwrap();
    let headers = [
        ("host", "cache.test"),
        ("x-amz-date", date_text),
        ("x-amz-content-sha256", UNSIGNED_PAYLOAD),
    ];
    let path = format!("/bucket/{target}");
    let req = Request::new(method, &path, query, &headers, UNSIGNED_PAYLOAD);
    let mut out = [0u8; 1024];
    let scope = Scope::new(id, secret, REGION, "s3", &date);
    let n = authorization(&req, &scope, &mut out).unwrap();
    let auth = core::str::from_utf8(&out[..n]).unwrap();
    let pairs: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let suffix = if pairs.is_empty() {
        String::new()
    } else {
        format!("?{}", pairs.join("&"))
    };
    let head = format!(
        "{method} {path}{suffix} HTTP/1.1\r\nHost: cache.test\r\nx-amz-date: {date_text}\r\n\
         x-amz-content-sha256: {UNSIGNED_PAYLOAD}\r\nAuthorization: {auth}\r\n\
         Content-Length: {}\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

#[test]
fn a_key_that_may_only_read_may_not_write_and_lists_only_its_prefixes() {
    let (mut f, bytes) = front(5);
    let now = f.io.unix_secs();
    let requests = [
        signed_call(("PUT", "obj", &[]), READER, now, b"hello"),
        signed_call(("DELETE", "obj", &[]), READER, now, b""),
        signed_call(("PUT", "tables/t", &[]), NARROW, now, b"hello"),
        signed_call(("GET", "", &[("list-type", "2")]), NARROW, now, b""),
    ];
    for (i, request) in requests.iter().enumerate() {
        f.start(i, request, 10_000);
    }
    f.wait(1_000_000_000);
    for i in 0..4 {
        assert_eq!(status(&mut f, i), "HTTP/1.1 403 Forbidden", "request {i}");
    }
    assert_eq!(f.server.requests(), 0, "nothing reached the origin");
    assert_eq!(f.server.object("/obj"), Some(&bytes[..]));
    let listing = [("list-type", "2"), ("prefix", "tables%2F")];
    f.start(
        4,
        &signed_call(("GET", "", &listing), NARROW, now, b""),
        10_000,
    );
    f.wait(1_000_000_000);
    assert_eq!(status(&mut f, 4), "HTTP/1.1 200 OK", "its own prefix");
    assert_eq!(f.cache.counts().listed(), 1);
}

#[test]
fn a_key_that_may_only_read_reads_a_part_of_an_upload() {
    let (mut f, _) = front(3);
    let now = f.io.unix_secs();
    let (key, id) = ("uploads/u", "sim-upload-1");
    let begin = signed_call(("POST", key, &[("uploads", "")]), WRITER, now, b"");
    f.start(0, &begin, 10_000);
    f.wait(1_000_000_000);
    assert_eq!(status(&mut f, 0), "HTTP/1.1 200 OK", "the upload begun");
    let part = [("partNumber", "1"), ("uploadId", id)];
    f.start(
        1,
        &signed_call(("PUT", key, &part), WRITER, now, b"part one"),
        10_000,
    );
    f.wait(1_000_000_000);
    assert_eq!(status(&mut f, 1), "HTTP/1.1 200 OK", "its part stored");
    let read = [("part", ""), ("partNumber", "1"), ("uploadId", id)];
    f.start(
        2,
        &signed_call(("GET", key, &read), READER, now, b""),
        10_000,
    );
    f.wait(1_000_000_000);
    assert_eq!(status(&mut f, 2), "HTTP/1.1 200 OK", "a GetPart is a read");
    assert_eq!(split(&f.received(2)).1, b"part one");
}
