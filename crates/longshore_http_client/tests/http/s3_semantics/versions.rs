// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Delete markers: with versions kept, a delete leaves one as the key's
//! current version, and reads, listings, copies and batch erases treat
//! the key as missing until a store replaces it.

use super::origin::*;

#[test]
fn a_delete_leaves_a_marker_that_reads_answer_with() {
    let mut o = Origin::new(20);
    o.server().keep_versions();
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let deleted = o.exchange(&request("DELETE", "/k", &[]));
    assert_eq!(deleted.status, "HTTP/1.1 204 No Content");
    assert_eq!(
        deleted.lines,
        [
            "Content-Length: 0",
            "x-amz-delete-marker: true",
            "x-amz-version-id: sim-v2",
            &request_id(2)
        ]
    );
    assert_eq!(o.server().object("/k"), None);
    let doc = no_such_key("k");
    let get = o.exchange(&request("GET", "/k", &[]));
    assert_eq!(get.status, "HTTP/1.1 404 Not Found");
    assert_eq!(
        get.lines,
        [
            &format!("Content-Length: {}", doc.len()),
            "Content-Type: application/xml",
            "x-amz-delete-marker: true",
            "x-amz-version-id: sim-v2",
            &request_id(3)
        ]
    );
    assert_eq!(get.text(), doc);
    let head = o.exchange(&request("HEAD", "/k", &[]));
    assert_eq!(head.status, "HTTP/1.1 404 Not Found");
    assert_eq!(
        head.lines,
        [
            "Content-Length: 0",
            "x-amz-delete-marker: true",
            "x-amz-version-id: sim-v2",
            &request_id(4)
        ]
    );
    // A store replaces the marker.
    let put = o.exchange(&with_body("PUT", "/k", &[], b"again"));
    assert_eq!(put.header("x-amz-version-id"), Some("sim-v3"));
    let replaced = o.exchange(&request("GET", "/k", &[]));
    assert_eq!(
        (replaced.status.as_str(), replaced.text()),
        ("HTTP/1.1 200 OK", "again")
    );
    assert_eq!(o.server().object("/k"), Some(&b"again"[..]));
}

#[test]
fn a_marker_is_not_listed_copied_or_erased_as_an_object() {
    let mut o = Origin::new(21);
    o.server().keep_versions();
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let _: Answer = o.exchange(&with_body("PUT", "/l", &[], b"other"));
    let _: Answer = o.exchange(&request("DELETE", "/k", &[]));
    let listing = o.exchange(&request("GET", "/?list-type=2", &[]));
    assert_eq!(
        listing.text(),
        "<ListBucketResult><Contents><Key>l</Key><ETag>&#34;00000005C87D8DF5&#34;</ETag>\
         <Size>5</Size></Contents><IsTruncated>false</IsTruncated></ListBucketResult>"
    );
    let copy = o.exchange(&with_body(
        "PUT",
        "/c",
        &["x-amz-copy-source: /bucket/k"],
        b"",
    ));
    assert_eq!(copy.status, "HTTP/1.1 404 Error");
    assert_eq!(o.server().object("/c"), None);
    let erase = "<Delete><Object><Key>k</Key></Object></Delete>";
    let erased = o.exchange(&with_body("POST", "/?delete=", &[], erase.as_bytes()));
    assert_eq!(erased.status, "HTTP/1.1 200 OK");
    // The marker is still the key's current version.
    let get = o.exchange(&request("GET", "/k", &[]));
    assert_eq!(get.header("x-amz-delete-marker"), Some("true"));
    assert_eq!(get.header("x-amz-version-id"), Some("sim-v3"));
    // A second delete finds no object, and leaves the marker as it is.
    let again = o.exchange(&request("DELETE", "/k", &[]));
    assert_eq!(again.lines, ["Content-Length: 0"]);
    // If-None-Match: * stores over a marker: there is no object.
    let put = o.exchange(&with_body("PUT", "/k", &["If-None-Match: *"], b"new"));
    assert_eq!(put.status, "HTTP/1.1 200 OK");
}

#[test]
fn a_delete_naming_the_current_version_removes_it_for_good() {
    let mut o = Origin::new(22);
    o.server().keep_versions();
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let other = o.exchange(&request("DELETE", "/k?versionId=sim-v9", &[]));
    assert_eq!(other.lines, ["Content-Length: 0"]);
    assert_eq!(o.server().object("/k"), Some(&b"hello"[..]));
    let _: Answer = o.exchange(&request("DELETE", "/k", &[]));
    let gone = o.exchange(&request("DELETE", "/k?versionId=sim-v2", &[]));
    assert_eq!(
        gone.lines,
        [
            "Content-Length: 0",
            "x-amz-delete-marker: true",
            "x-amz-version-id: sim-v2",
            &request_id(4)
        ]
    );
    let get = o.exchange(&request("GET", "/k", &[]));
    assert_eq!(
        get.header("x-amz-delete-marker"),
        None,
        "the marker is gone too"
    );
    assert_eq!(get.text(), no_such_key("k"));
}

#[test]
fn without_versions_a_delete_leaves_no_marker() {
    let mut o = Origin::new(23);
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let deleted = o.exchange(&request("DELETE", "/k", &[]));
    assert_eq!(
        (deleted.status.as_str(), deleted.lines.as_slice()),
        (
            "HTTP/1.1 204 No Content",
            &["Content-Length: 0".to_owned()][..]
        )
    );
    let get = o.exchange(&request("GET", "/k", &[]));
    let doc = no_such_key("k");
    assert_eq!(
        get.lines,
        [
            &format!("Content-Length: {}", doc.len()),
            "Content-Type: application/xml"
        ]
    );
}
