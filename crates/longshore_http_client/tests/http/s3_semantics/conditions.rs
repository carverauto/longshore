// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The preconditions of a read, in RFC 9110 §13.2.2's order, the 304 that
//! answers one, and the condition on a delete.

use super::origin::*;

/// An origin with versions kept and `/k` stored with lines a 304 carries
/// and lines it does not. Returns it and the object's `ETag`.
fn stored(seed: u64) -> (Origin, String) {
    let mut o = Origin::new(seed);
    o.server().keep_versions();
    let headers = [
        "Content-Type: text/plain",
        "Cache-Control: max-age=60",
        "x-amz-meta-a: 1",
        "Expires: Thu, 01 Jan 2099 00:00:00 GMT",
        "x-amz-server-side-encryption: AES256",
    ];
    let put = o.exchange(&with_body("PUT", "/k", &headers, b"hello"));
    let tag = put.header("ETag").unwrap().to_owned();
    (o, tag)
}

/// The status of a GET of `/k` with `headers`.
fn status_of(o: &mut Origin, headers: &[&str]) -> String {
    o.exchange(&request("GET", "/k", headers)).status
}

const OK: &str = "HTTP/1.1 200 OK";
const NOT_MODIFIED: &str = "HTTP/1.1 304 Not Modified";
const FAILED: &str = "HTTP/1.1 412 Precondition Failed";

#[test]
fn not_modified_carries_only_its_lines_and_no_body() {
    let (mut o, tag) = stored(10);
    for (n, method) in [(2, "GET"), (3, "HEAD")] {
        let a = o.exchange(&request(method, "/k", &[&format!("If-None-Match: {tag}")]));
        assert_eq!(a.status, NOT_MODIFIED, "{method}");
        assert_eq!(
            a.lines,
            [
                &format!("ETag: {tag}"),
                LAST_MODIFIED,
                "Cache-Control: max-age=60",
                "Expires: Thu, 01 Jan 2099 00:00:00 GMT",
                "x-amz-version-id: sim-v1",
                "x-amz-server-side-encryption: AES256",
                &request_id(n)
            ]
        );
        assert!(a.body.is_empty());
    }
    // The connection goes on: the 304 ended where its head did.
    let a = o.exchange(&request("GET", "/k", &[]));
    assert_eq!((a.status.as_str(), a.text()), (OK, "hello"));
}

#[test]
fn entity_tags_are_compared_weakly_for_none_match_and_strongly_for_match() {
    let (mut o, tag) = stored(11);
    let bare = tag.trim_matches('"');
    for (header, status) in [
        (format!("If-None-Match: \"other\", W/{tag}"), NOT_MODIFIED),
        (format!("If-None-Match: {bare}"), NOT_MODIFIED),
        ("If-None-Match: *".to_owned(), NOT_MODIFIED),
        ("If-None-Match: \"other\"".to_owned(), OK),
        (format!("If-Match: W/{tag}"), FAILED),
        (format!("If-Match: \"other\", {tag}"), OK),
        (format!("If-Match: {bare}"), OK),
        ("If-Match: *".to_owned(), OK),
        ("If-Match: \"other\"".to_owned(), FAILED),
    ] {
        assert_eq!(status_of(&mut o, &[&header]), status, "{header}");
    }
}

#[test]
fn dates_are_read_as_imf_fixdates_and_others_ignored() {
    let (mut o, _) = stored(12);
    for (header, status) in [
        (
            "If-Modified-Since: Wed, 21 Oct 2015 07:28:00 GMT",
            NOT_MODIFIED,
        ),
        (
            "If-Modified-Since: Sat, 29 Feb 2020 00:00:00 GMT",
            NOT_MODIFIED,
        ),
        ("If-Modified-Since: Wed, 21 Oct 2015 07:27:59 GMT", OK),
        // Not a day of 2015, a form RFC 9110 obsoletes, and no date at all.
        ("If-Modified-Since: Sun, 29 Feb 2015 00:00:00 GMT", OK),
        ("If-Modified-Since: Wednesday, 21-Oct-15 07:28:00 GMT", OK),
        ("If-Modified-Since: yesterday", OK),
        ("If-Unmodified-Since: Wed, 21 Oct 2015 07:27:59 GMT", FAILED),
        ("If-Unmodified-Since: Wed, 21 Oct 2015 07:28:00 GMT", OK),
        ("If-Unmodified-Since: Thu, 01 Jan 1970 00:00:00 GMT", FAILED),
        ("If-Unmodified-Since: Wed, 32 Oct 2015 07:28:00 GMT", OK),
        ("If-Unmodified-Since: Wed, 21 Oct 2015 24:00:00 GMT", OK),
    ] {
        assert_eq!(status_of(&mut o, &[header]), status, "{header}");
    }
}

#[test]
fn conditions_are_judged_in_rfc_9110_order() {
    let (mut o, tag) = stored(13);
    let matching = format!("If-Match: {tag}");
    let none_matching = format!("If-None-Match: {tag}");
    let earlier = "If-Unmodified-Since: Wed, 21 Oct 2015 07:00:00 GMT";
    let later = "If-Modified-Since: Thu, 01 Jan 2099 00:00:00 GMT";
    for (headers, status) in [
        // With If-Match, If-Unmodified-Since is not looked at.
        (vec![matching.as_str(), earlier], OK),
        // If-Match comes before If-None-Match.
        (vec!["If-Match: \"other\"", none_matching.as_str()], FAILED),
        // If-Unmodified-Since comes before If-None-Match.
        (vec![earlier, none_matching.as_str()], FAILED),
        // With If-None-Match, If-Modified-Since is not looked at.
        (vec!["If-None-Match: \"other\"", later], OK),
        (
            vec![matching.as_str(), none_matching.as_str()],
            NOT_MODIFIED,
        ),
    ] {
        assert_eq!(status_of(&mut o, &headers), status, "{headers:?}");
    }
}

#[test]
fn a_failed_read_condition_is_answered_with_s3s_document() {
    let (mut o, _) = stored(14);
    let doc = error_document(
        "PreconditionFailed",
        "At least one of the pre-conditions you specified did not hold",
        "",
    );
    let get = o.exchange(&request("GET", "/k", &["If-Match: \"other\""]));
    assert_eq!(get.status, FAILED);
    assert_eq!(
        get.lines,
        [
            &format!("Content-Length: {}", doc.len()),
            "Content-Type: application/xml"
        ]
    );
    assert_eq!(get.text(), doc);
    let head = o.exchange(&request("HEAD", "/k", &["If-Match: \"other\""]));
    assert_eq!(head.status, FAILED);
    assert_eq!(
        (head.lines.as_slice(), head.body.len()),
        (&["Content-Length: 0".to_owned()][..], 0)
    );
}

#[test]
fn a_delete_whose_tag_does_not_match_leaves_the_object() {
    let mut o = Origin::new(15);
    let put = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let tag = put.header("ETag").unwrap().to_owned();
    let refused = o.exchange(&request("DELETE", "/k", &["If-Match: \"other\""]));
    let doc = error_document(
        "PreconditionFailed",
        "At least one of the pre-conditions you specified did not hold",
        "",
    );
    assert_eq!(
        (refused.status.as_str(), refused.text()),
        (FAILED, doc.as_str())
    );
    assert_eq!(o.server().object("/k"), Some(&b"hello"[..]));
    let deleted = o.exchange(&request("DELETE", "/k", &[&format!("If-Match: {tag}")]));
    assert_eq!(deleted.status, "HTTP/1.1 204 No Content");
    assert_eq!(o.server().object("/k"), None);
    let missing = o.exchange(&request("DELETE", "/k", &[&format!("If-Match: {tag}")]));
    assert_eq!(
        (missing.status.as_str(), missing.text()),
        ("HTTP/1.1 404 Not Found", no_such_key("k").as_str())
    );
    // Without a condition a delete of what is not there succeeds, as before.
    let plain = o.exchange(&request("DELETE", "/k", &[]));
    assert_eq!(plain.status, "HTTP/1.1 204 No Content");
}
