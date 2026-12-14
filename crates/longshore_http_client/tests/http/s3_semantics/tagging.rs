// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An object's tags: put, read and deleted through `/key?tagging`, counted
//! on every read of the object, and cleared when the object is stored again.

use super::origin::*;

const TAGS: &str = "<Tagging><TagSet><Tag><Key>a</Key><Value>1</Value></Tag>\
                    <Tag><Key>b</Key><Value>2</Value></Tag></TagSet></Tagging>";
const NO_TAGS: &str =
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Tagging><TagSet></TagSet></Tagging>";

#[test]
fn tags_are_kept_given_back_counted_and_deleted() {
    let mut o = Origin::new(40);
    o.server().keep_versions();
    let put = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let tag = put.header("ETag").unwrap().to_owned();
    let tagged = o.exchange(&with_body("PUT", "/k?tagging", &[], TAGS.as_bytes()));
    assert_eq!(tagged.status, "HTTP/1.1 200 OK");
    assert_eq!(
        tagged.lines,
        [
            "Content-Length: 0",
            "x-amz-version-id: sim-v1",
            &request_id(2)
        ]
    );
    let read = o.exchange(&request("GET", "/k?tagging", &[]));
    assert_eq!(read.status, "HTTP/1.1 200 OK");
    assert_eq!(
        read.lines,
        [
            &format!("Content-Length: {}", TAGS.len()),
            "Content-Type: application/xml",
            "x-amz-version-id: sim-v1",
            &request_id(3)
        ]
    );
    assert_eq!(read.text(), TAGS);
    let get = o.exchange(&request("GET", "/k", &[]));
    assert_eq!(
        get.lines,
        [
            "Content-Length: 5",
            &format!("ETag: {tag}"),
            LAST_MODIFIED,
            "x-amz-tagging-count: 2",
            "x-amz-version-id: sim-v1",
            &request_id(4)
        ]
    );
    let deleted = o.exchange(&request("DELETE", "/k?tagging", &[]));
    assert_eq!(deleted.status, "HTTP/1.1 204 No Content");
    assert_eq!(
        deleted.lines,
        [
            "Content-Length: 0",
            "x-amz-version-id: sim-v1",
            &request_id(5)
        ]
    );
    assert_eq!(
        o.server().object("/k"),
        Some(&b"hello"[..]),
        "the object stays"
    );
    let none = o.exchange(&request("GET", "/k?tagging", &[]));
    assert_eq!(none.text(), NO_TAGS);
    let head = o.exchange(&request("HEAD", "/k", &[]));
    assert_eq!(head.header("x-amz-tagging-count"), None);
}

#[test]
fn storing_the_object_again_clears_its_tags() {
    let mut o = Origin::new(41);
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let _: Answer = o.exchange(&with_body("PUT", "/k?tagging", &[], TAGS.as_bytes()));
    let head = o.exchange(&request("HEAD", "/k", &[]));
    assert_eq!(head.header("x-amz-tagging-count"), Some("2"));
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"again"));
    let none = o.exchange(&request("GET", "/k?tagging", &[]));
    assert_eq!(
        none.lines,
        [
            &format!("Content-Length: {}", NO_TAGS.len()),
            "Content-Type: application/xml",
            &request_id(5)
        ]
    );
    assert_eq!(none.text(), NO_TAGS);
}

#[test]
fn tags_too_long_malformed_or_of_a_missing_key_are_refused() {
    let mut o = Origin::new(42);
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let long = format!(
        "<Tagging><TagSet><Tag><Key>a</Key><Value>{}</Value></Tag></TagSet></Tagging>",
        "v".repeat(1000)
    );
    for (body, code, message) in [
        (
            long.as_str(),
            "InvalidTag",
            "The TagSet is larger than this store keeps.",
        ),
        (
            "<Tagging><TagSet>",
            "MalformedXML",
            "The XML you provided was not well-formed or did not validate against our \
             published schema",
        ),
    ] {
        let a = o.exchange(&with_body("PUT", "/k?tagging", &[], body.as_bytes()));
        assert_eq!(a.status, "HTTP/1.1 400 Bad Request", "{code}");
        assert_eq!(a.text(), error_document(code, message, ""));
    }
    let none = o.exchange(&request("GET", "/k?tagging", &[]));
    assert_eq!(none.text(), NO_TAGS, "nothing refused was kept");
    for req in [
        request("GET", "/gone?tagging", &[]),
        with_body("PUT", "/gone?tagging", &[], TAGS.as_bytes()),
        request("DELETE", "/gone?tagging", &[]),
    ] {
        let a = o.exchange(&req);
        assert_eq!(a.status, "HTTP/1.1 404 Not Found");
        assert_eq!(a.text(), no_such_key("gone"));
    }
}

#[test]
fn a_put_of_tags_with_a_copy_header_is_about_the_tags() {
    // S3 answers a PUT of `?tagging` as PutObjectTagging whatever else it
    // carries: a copy header does not make it a copy.
    let mut o = Origin::new(43);
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let _: Answer = o.exchange(&with_body("PUT", "/other", &[], b"other"));
    let copy = ["x-amz-copy-source: /bucket/other"];
    let tagged = o.exchange(&with_body("PUT", "/k?tagging", &copy, TAGS.as_bytes()));
    assert_eq!(tagged.status, "HTTP/1.1 200 OK");
    assert_eq!(tagged.text(), "", "no CopyObjectResult");
    assert_eq!(o.exchange(&request("GET", "/k?tagging", &[])).text(), TAGS);
    assert_eq!(
        o.server().object("/k"),
        Some(&b"hello"[..]),
        "nothing copied"
    );
    let empty = o.exchange(&with_body("PUT", "/k?tagging", &copy, b""));
    assert_eq!(
        empty.status, "HTTP/1.1 400 Bad Request",
        "an empty tag set is no document"
    );
}
