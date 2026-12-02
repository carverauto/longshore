// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cache is transparent to the headers that describe an object: a
//! client reading through it gets every one the origin sends, in order,
//! from a fill, from memory, from disk and in a range; one the origin
//! changes at the same ETag is seen under `validate`; an object whose
//! lines do not fit the room planned for them is relayed with all of
//! them; and a path the cache knows without them asks before its hit.
//! Every answer is held against the origin's own answer to the same
//! request, line for line, less the lines of one answer.

use crate::front::{body, call, get, head, split, Front, Plan, BLOCK};
use crate::rig::ORIGIN_ADDR;
use crate::writes::ask;

/// What a PUT of `obj` carries that describes it.
const DESCRIBING: &str = "Content-Type: text/csv\r\nCache-Control: max-age=60, private\r\n\
Content-Disposition: attachment; filename=\"a b.csv\"\r\nx-amz-meta-alpha: one\r\n\
x-amz-meta-beta: two words\r\nContent-Language: de\r\nx-amz-meta-gamma: 3\r\n";

/// The lines of an answer's head that describe its object: every one but
/// the lines of that one answer, names in lower case.
fn described(head: &str) -> Vec<(String, String)> {
    const OWN: [&str; 7] = [
        "content-length",
        "accept-ranges",
        "content-range",
        "connection",
        "date",
        "x-amz-request-id",
        "x-amz-id-2",
    ];
    head.split("\r\n")
        .skip(1)
        .filter_map(|line| line.split_once(": "))
        .map(|(n, v)| (n.to_ascii_lowercase(), v.to_string()))
        .filter(|(n, _)| !OWN.contains(&n.as_str()))
        .collect()
}

/// Client `i` sends `request` to the origin itself, around the cache:
/// the answer's head and body.
fn at_origin(f: &mut Front, i: usize, request: &[u8]) -> (String, Vec<u8>) {
    f.peers[i].start(&mut f.io, ORIGIN_ADDR, request, 1 << 20);
    f.wait(1_000_000_000);
    let got = f.received(i);
    let (head, body) = split(&got);
    (head, body.to_vec())
}

/// `method` of `obj` at the origin, as a client of it asks.
fn origin_request(method: &str, key: &str, more: &str) -> Vec<u8> {
    format!("{method} /{key} HTTP/1.1\r\nHost: bucket.objects.test\r\n{more}\r\n").into_bytes()
}

/// A front of `peers` clients, `obj` of `len` bytes PUT through the cache
/// by client 0 with [`DESCRIBING`].
fn written(plan: Plan, len: usize) -> (Front, Vec<u8>) {
    let mut f = Front::new(plan);
    let bytes = body(9, len);
    let (head, _) = ask(&mut f, 0, &call("PUT", "obj", DESCRIBING, &bytes));
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    (f, bytes)
}

#[test]
fn a_put_with_metadata_reads_back_as_the_origin_describes_it() {
    let (mut f, bytes) = written(Plan::new(6, 8), 1000);
    let (origin_get, _) = at_origin(&mut f, 1, &origin_request("GET", "obj", ""));
    let (origin_head, _) = at_origin(&mut f, 2, &origin_request("HEAD", "obj", ""));
    let lines = described(&origin_get);
    for name in [
        "content-type",
        "cache-control",
        "content-disposition",
        "x-amz-meta-beta",
    ] {
        assert!(lines.iter().any(|(n, _)| n == name), "{name}: {origin_get}");
    }
    // A GET (a miss: the HEAD that describes it, then its block), then a
    // HEAD, then a GET again (a hit from memory).
    let (got_head, got) = ask(&mut f, 3, &get("obj", ""));
    assert_eq!((described(&got_head), got), (lines.clone(), bytes.clone()));
    let (head_head, _) = ask(&mut f, 4, &head("obj", ""));
    assert_eq!(described(&head_head), described(&origin_head));
    let hits = f.cache.counts().memory_hits();
    let (again, hit) = ask(&mut f, 5, &get("obj", ""));
    assert_eq!((described(&again), hit), (lines, bytes));
    assert_eq!(f.cache.counts().memory_hits(), hits + 1, "a hit");
}

#[test]
fn a_put_of_a_whole_block_reads_back_described() {
    let (mut f, bytes) = written(Plan::new(3, 8), BLOCK as usize);
    let (origin_get, _) = at_origin(&mut f, 1, &origin_request("GET", "obj", ""));
    let (got_head, got) = ask(&mut f, 2, &get("obj", ""));
    assert_eq!((described(&got_head), got), (described(&origin_get), bytes));
}

#[test]
fn a_range_and_a_hit_from_disk_carry_every_line() {
    let mut plan = Plan::new(6, 2);
    plan.store = plan.store.with_disk(8, 1);
    let mut f = Front::new(plan);
    f.disk_ready();
    let bytes = body(3, 3 * BLOCK as usize);
    let (stored, _) = ask(
        &mut f,
        0,
        &call("PUT", "big", DESCRIBING, &bytes[..BLOCK as usize]),
    );
    assert!(stored.starts_with("HTTP/1.1 200 OK"), "{stored}");
    let _: Option<&[u8]> = f.server.store_object("/three", &bytes);
    let (origin_get, _) = at_origin(&mut f, 1, &origin_request("GET", "big", ""));
    let lines = described(&origin_get);
    let range = "Range: bytes=10-19\r\n";
    let (part, got) = ask(&mut f, 2, &get("big", range));
    assert!(part.starts_with("HTTP/1.1 206 "), "{part}");
    assert_eq!(
        (described(&part), &got[..]),
        (lines.clone(), &bytes[10..20])
    );
    // Two other objects' blocks push the first to disk.
    let (_, _) = ask(&mut f, 3, &get("three", "Range: bytes=0-0\r\n"));
    let (_, _) = ask(
        &mut f,
        5,
        &get("three", &format!("Range: bytes={BLOCK}-{BLOCK}\r\n")),
    );
    f.steps(50);
    let disk_hits = f.cache.counts().disk_hits();
    let (from_disk, whole) = ask(&mut f, 4, &get("big", ""));
    assert_eq!(f.cache.counts().disk_hits(), disk_hits + 1, "{from_disk}");
    assert_eq!(
        (described(&from_disk), whole),
        (lines, bytes[..BLOCK as usize].to_vec())
    );
}

#[test]
fn metadata_replaced_around_the_cache_at_the_same_etag_is_seen_under_validate() {
    let mut plan = Plan::new(6, 8);
    plan.modes = Some("0: validate\n");
    let (mut f, _) = written(plan, 300);
    let (first, _) = ask(&mut f, 1, &get("obj", ""));
    assert!(first.contains("x-amz-meta-alpha: one\r\n"), "{first}");
    let replace = "x-amz-copy-source: /bucket/obj\r\nx-amz-metadata-directive: REPLACE\r\n\
                   Content-Type: image/png\r\nx-amz-meta-alpha: changed\r\nContent-Length: 0\r\n";
    let (copied, _) = at_origin(&mut f, 2, &origin_request("PUT", "obj", replace));
    assert!(copied.starts_with("HTTP/1.1 200 OK"), "{copied}");
    let (origin_get, _) = at_origin(&mut f, 3, &origin_request("GET", "obj", ""));
    let (after, _) = ask(&mut f, 4, &get("obj", ""));
    assert_eq!(etag(&after), etag(&first), "the same object");
    assert_eq!(described(&after), described(&origin_get));
    assert!(after.contains("x-amz-meta-alpha: changed\r\n"), "{after}");
    assert!(!after.contains("x-amz-meta-beta"), "{after}");
}

/// The ETag line of `head`.
fn etag(head: &str) -> &str {
    head.split("\r\n")
        .find(|l| l.starts_with("ETag: "))
        .unwrap_or_default()
}

#[test]
fn an_object_whose_lines_do_not_fit_is_relayed_with_all_of_them() {
    let mut plan = Plan::new(5, 8);
    plan.store = plan.store.with_headers_max(64);
    let (mut f, bytes) = written(plan, 2000);
    let (origin_get, _) = at_origin(&mut f, 1, &origin_request("GET", "obj", ""));
    let lines = described(&origin_get);
    for i in 2..4 {
        let (got_head, got) = ask(&mut f, i, &get("obj", ""));
        assert_eq!((described(&got_head), &got), (lines.clone(), &bytes));
    }
    let counts = f.cache.counts();
    assert_eq!(
        (counts.undescribed(), counts.passed()),
        (2, 2),
        "relayed, both"
    );
    assert_eq!(
        counts.memory_hits(),
        0,
        "nothing of it served from the cache"
    );
    let (head_head, _) = ask(&mut f, 4, &head("obj", ""));
    assert_eq!(described(&head_head), lines);
}

#[test]
fn a_path_kept_from_an_earlier_run_asks_what_describes_it_before_its_hit() {
    let mut f = Front::new(Plan::new(2, 8));
    let bytes = body(4, 500);
    f.restored("obj", &bytes);
    let before = f.server.requests();
    let (got_head, got) = ask(&mut f, 0, &get("obj", ""));
    assert_eq!(got, bytes);
    assert!(got_head.contains("Last-Modified: "), "{got_head}");
    assert_eq!(
        f.server.requests(),
        before + 1,
        "one HEAD, and the block a hit"
    );
    assert_eq!(f.cache.counts().memory_hits(), 1);
    let (_, _) = ask(&mut f, 1, &get("obj", ""));
    assert_eq!(f.server.requests(), before + 1, "known now");
}

#[test]
fn an_origins_refusal_document_is_passed_on_whole() {
    let mut f = Front::new(Plan::new(2, 8));
    let replace = "x-amz-copy-source: /bucket/missing\r\n";
    let direct = origin_request("PUT", "dst", &format!("{replace}Content-Length: 0\r\n"));
    let (theirs, their_doc) = at_origin(&mut f, 0, &direct);
    let (ours, our_doc) = ask(&mut f, 1, &call("PUT", "dst", replace, b""));
    // The origin's status (its reason phrase is its own).
    assert_eq!(ours.get(..12), theirs.get(..12), "{ours}");
    assert_eq!(our_doc, their_doc, "byte for byte");
    assert!(String::from_utf8_lossy(&our_doc).contains("<Code>NoSuchKey</Code>"));
}
