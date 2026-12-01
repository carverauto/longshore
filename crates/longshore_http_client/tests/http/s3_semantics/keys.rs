// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a request says about who it is from and what it may read: a
//! customer's encryption key, a requester who pays, and the account the
//! bucket is expected to belong to.

use super::origin::*;

const ALGORITHM: &str = "x-amz-server-side-encryption-customer-algorithm: AES256";
const KEY: &str =
    "x-amz-server-side-encryption-customer-key: a2V5a2V5a2V5a2V5a2V5a2V5a2V5a2V5a2V5a2V5a2U=";
const MD5: &str = "x-amz-server-side-encryption-customer-key-MD5: bWQ1bWQ1bWQ1bWQ1bWQ1bQ==";
const OTHER_MD5: &str = "x-amz-server-side-encryption-customer-key-MD5: b3RoZXJvdGhlcm90aGVyMQ==";
const XML: &str = "Content-Type: application/xml";

#[test]
fn an_object_stored_under_a_customer_key_is_read_only_with_it() {
    let mut o = Origin::new(30);
    let put = o.exchange(&with_body("PUT", "/k", &[ALGORITHM, KEY, MD5], b"hello"));
    let tag = put.header("ETag").unwrap().to_owned();
    assert_eq!(
        put.lines,
        [
            "Content-Length: 0",
            &format!("ETag: {tag}"),
            ALGORITHM,
            MD5,
            &request_id(1)
        ]
    );
    for (n, method) in [(2, "GET"), (3, "HEAD")] {
        let a = o.exchange(&request(method, "/k", &[ALGORITHM, KEY, MD5]));
        assert_eq!(a.status, "HTTP/1.1 200 OK", "{method}");
        assert_eq!(
            a.lines,
            [
                "Content-Length: 5",
                &format!("ETag: {tag}"),
                LAST_MODIFIED,
                ALGORITHM,
                MD5,
                &request_id(n)
            ]
        );
    }
    let doc = error_document(
        "InvalidRequest",
        "The object was stored using a form of Server Side Encryption. The correct \
         parameters must be provided to retrieve the object.",
        "",
    );
    for headers in [&[][..], &[ALGORITHM, KEY, OTHER_MD5], &[ALGORITHM, MD5]] {
        let get = o.exchange(&request("GET", "/k", headers));
        assert_eq!(get.status, "HTTP/1.1 400 Bad Request", "{headers:?}");
        assert_eq!(get.lines, [&format!("Content-Length: {}", doc.len()), XML]);
        assert_eq!(get.text(), doc);
        let head = o.exchange(&request("HEAD", "/k", headers));
        assert_eq!(head.status, "HTTP/1.1 400 Bad Request", "{headers:?}");
        assert_eq!(
            (head.lines.as_slice(), head.body.len()),
            (&["Content-Length: 0".to_owned()][..], 0)
        );
    }
}

#[test]
fn a_customer_key_is_refused_for_an_object_stored_without_one() {
    let mut o = Origin::new(31);
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let get = o.exchange(&request("GET", "/k", &[ALGORITHM, KEY, MD5]));
    assert_eq!(get.status, "HTTP/1.1 400 Bad Request");
    assert_eq!(
        get.text(),
        error_document(
            "InvalidRequest",
            "The encryption parameters are not applicable to this object.",
            ""
        )
    );
    // A store with part of a key is refused, and nothing is stored.
    let put = o.exchange(&with_body("PUT", "/j", &[ALGORITHM, MD5], b"hello"));
    assert_eq!(put.status, "HTTP/1.1 400 Bad Request");
    assert_eq!(put.header("Content-Type"), Some("application/xml"));
    assert_eq!(o.server().object("/j"), None);
}

#[test]
fn a_requester_who_pays_is_told_so_on_every_answer() {
    let mut o = Origin::new(32);
    let payer = "x-amz-request-payer: requester";
    let charged = "x-amz-request-charged: requester";
    let put = o.exchange(&with_body("PUT", "/k", &[payer], b"hello"));
    let tag = put.header("ETag").unwrap().to_owned();
    assert_eq!(
        put.lines,
        [
            "Content-Length: 0",
            &format!("ETag: {tag}"),
            &request_id(1),
            charged
        ]
    );
    let get = o.exchange(&request("GET", "/k", &[payer]));
    assert_eq!(get.lines.last().map(String::as_str), Some(charged));
    let not_modified = o.exchange(&request(
        "GET",
        "/k",
        &[payer, &format!("If-None-Match: {tag}")],
    ));
    assert_eq!(
        not_modified.lines,
        [
            &format!("ETag: {tag}"),
            LAST_MODIFIED,
            &request_id(3),
            charged
        ]
    );
    let missing = o.exchange(&request("GET", "/gone", &[payer]));
    let len = no_such_key("gone").len();
    assert_eq!(
        missing.lines,
        [&format!("Content-Length: {len}"), XML, charged]
    );
    let unpaid = o.exchange(&request("GET", "/k", &[]));
    assert_eq!(unpaid.header("x-amz-request-charged"), None);
}

#[test]
fn a_request_for_another_owners_bucket_is_refused_and_does_nothing() {
    let mut o = Origin::new(33);
    let ours = "x-amz-expected-bucket-owner: 111122223333";
    let theirs = "x-amz-expected-bucket-owner: 444455556666";
    let put = o.exchange(&with_body("PUT", "/k", &[ours], b"hello"));
    assert_eq!(put.status, "HTTP/1.1 200 OK");
    let doc = error_document("AccessDenied", "Access Denied", "");
    for req in [
        with_body("PUT", "/j", &[theirs], b"other"),
        with_body("PUT", "/k", &[theirs], b"other"),
        request("GET", "/k", &[theirs]),
        request("DELETE", "/k", &[theirs]),
    ] {
        let a = o.exchange(&req);
        assert_eq!(a.status, "HTTP/1.1 403 Forbidden");
        assert_eq!(a.lines, [&format!("Content-Length: {}", doc.len()), XML]);
        assert_eq!(a.text(), doc);
    }
    assert_eq!(o.server().object("/j"), None);
    assert_eq!(o.server().object("/k"), Some(&b"hello"[..]));
    let get = o.exchange(&request("GET", "/k", &[ours]));
    assert_eq!(
        (get.status.as_str(), get.text()),
        ("HTTP/1.1 200 OK", "hello")
    );
}
