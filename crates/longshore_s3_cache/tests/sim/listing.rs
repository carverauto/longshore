// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Listing through the cache: the origin's document relayed byte for
//! byte, each object it names learned, so that the first read of one
//! fetches a block at once and asks the origin nothing first; and a
//! listing in pages, its continuation token relayed as the client gives
//! it back.

use crate::front::{body, get, Front, Plan};
use crate::writes::{ask, ok_head};
use longshore_s3_cache::store::Path;

/// The listing the origin writes of `entries` (key, ETag, size), not
/// truncated: its ETags' quotes as character references.
fn listing(entries: &[(&str, &str, usize)]) -> String {
    let mut doc = String::from("<ListBucketResult>");
    for (key, etag, size) in entries {
        let etag = etag.replace('"', "&#34;");
        doc +=
            &format!("<Contents><Key>{key}</Key><ETag>{etag}</ETag><Size>{size}</Size></Contents>");
    }
    doc + "<IsTruncated>false</IsTruncated></ListBucketResult>"
}

#[test]
fn a_listing_is_relayed_whole_and_teaches_each_objects_etag_and_size() {
    let mut f = Front::new(Plan::new(3, 8));
    let (one, two) = (body(1, 300), body(2, 70_000));
    let e1 = f.put("logs/1", &one);
    let e2 = f.put("logs/2", &two);
    let _: String = f.put("other", &body(3, 10));
    let request = b"GET /bucket/?list-type=2&prefix=logs%2F HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    let (head, doc) = ask(&mut f, 0, request);
    let want = listing(&[("logs/1", &e1, 300), ("logs/2", &e2, 70_000)]);
    // The origin's head, as it gave it: this origin names no type.
    assert_eq!(
        head,
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", want.len())
    );
    assert_eq!(String::from_utf8(doc).unwrap(), want, "byte for byte");
    let counts = f.cache.counts();
    assert_eq!((counts.listings(), counts.listed()), (1, 2));
    let known = f.cache.store().known(Path::new(0, b"logs/2")).unwrap();
    assert_eq!((known.etag(), known.size()), (e2.as_bytes(), 70_000));
    let asked = f.server.requests();
    let read = ok_head(300, &e1);
    let (got_head, got) = ask(&mut f, 1, &get("logs/1", ""));
    assert_eq!((got_head, got), (read, one));
    // A listing says nothing of what describes an object: one HEAD
    // learns that, at the ETag the listing taught, and a GET the block.
    assert_eq!(
        f.server.requests(),
        asked + 2,
        "one HEAD that describes it, one GET of the block"
    );
    // An object of two blocks: its HEAD, and a ranged GET of each.
    let (_, got_two) = ask(&mut f, 2, &get("logs/2", ""));
    assert_eq!(got_two, two);
    assert_eq!(f.server.requests(), asked + 5, "a HEAD, and a GET a block");
    assert_eq!(f.cache.fills().counts().sights(), 0, "no path was unknown");
}

#[test]
fn a_listing_in_pages_relays_the_token_the_client_gives_back() {
    let mut f = Front::new(Plan::new(2, 8));
    for key in ["a", "b", "c"] {
        let _: String = f.put(key, &body(1, 10));
    }
    let first = b"GET /bucket/?list-type=2&max-keys=2 HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    let (_, doc) = ask(&mut f, 0, first);
    let doc = String::from_utf8(doc).unwrap();
    assert!(doc.contains("<IsTruncated>true</IsTruncated>"), "{doc}");
    let from = doc.find("<NextContinuationToken>").unwrap() + "<NextContinuationToken>".len();
    let token = &doc[from..doc.find("</NextContinuationToken>").unwrap()];
    let next = format!(
        "GET /bucket/?list-type=2&max-keys=2&continuation-token={token} HTTP/1.1\r\nHost: cache.test\r\n\r\n"
    );
    let (_, page) = ask(&mut f, 1, next.as_bytes());
    let page = String::from_utf8(page).unwrap();
    assert!(
        page.contains("<Key>c</Key>") && !page.contains("<Key>a</Key>"),
        "{page}"
    );
    assert_eq!(f.cache.counts().listed(), 3);
}

#[test]
fn a_listing_the_origin_refuses_is_passed_on() {
    let mut f = Front::new(Plan::new(1, 8));
    f.server.allow_listing_only_under("public/");
    let request = b"GET /bucket/?list-type=2&prefix=private HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    let (head, doc) = ask(&mut f, 0, request);
    assert!(head.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{head}");
    assert!(String::from_utf8(doc)
        .unwrap()
        .contains("<Code>AccessDenied</Code>"));
    assert!(f.let_go(&[]), "the document's chunk let go of");
}
