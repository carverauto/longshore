// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `GetPart` as Amazon S3 answers it (checked on it, 2026-12-03): its
//! parameters in any order, an upload known by its key and id together,
//! no part of an upload completed from parts not numbered 1 to n, a range
//! that ends before it starts ignored, and the conditions and version id
//! it does not take refused.

use super::origin::*;

const UPLOAD: &str = "sim-upload-1";

/// An upload to `/big` with `parts` stored, each `part<n>`.
fn upload_with(o: &mut Origin, parts: &[u32]) -> Vec<(u32, String)> {
    let begun = o.exchange(&request("POST", "/big?uploads=", &[]));
    assert!(begun.text().contains(UPLOAD), "{}", begun.text());
    let mut tags = Vec::new();
    for n in parts {
        let target = format!("/big?partNumber={n}&uploadId={UPLOAD}");
        let body = format!("part{n}");
        let put = o.exchange(&with_body("PUT", &target, &[], body.as_bytes()));
        assert_eq!(put.status, "HTTP/1.1 200 OK", "{target}");
        tags.push((*n, put.header("ETag").unwrap().trim_matches('"').to_owned()));
    }
    tags
}

/// Complete the upload to `/big` from the `listed` parts.
fn complete(o: &mut Origin, listed: &[(u32, String)]) {
    let parts: String = listed
        .iter()
        .map(|(n, tag)| {
            format!("<Part><PartNumber>{n}</PartNumber><ETag>&quot;{tag}&quot;</ETag></Part>")
        })
        .collect();
    let doc = format!("<CompleteMultipartUpload>{parts}</CompleteMultipartUpload>");
    let target = format!("/big?uploadId={UPLOAD}");
    let done = o.exchange(&with_body("POST", &target, &[], doc.as_bytes()));
    assert_eq!(done.status, "HTTP/1.1 200 OK", "{}", done.text());
}

/// The code of the error document `a` carries.
fn code(a: &Answer) -> &str {
    let text = a.text();
    let from = text.find("<Code>").map_or(0, |at| at + 6);
    let to = text.find("</Code>").unwrap_or(from);
    &text[from..to]
}

#[test]
fn the_parameters_of_a_get_part_stand_in_any_order() {
    let mut o = Origin::new(1);
    let _: Vec<(u32, String)> = upload_with(&mut o, &[1]);
    for target in [
        format!("/big?part&partNumber=1&uploadId={UPLOAD}"),
        format!("/big?part=&partNumber=1&uploadId={UPLOAD}"),
        format!("/big?uploadId={UPLOAD}&partNumber=1&part"),
        format!("/big?part&partNumber=1&uploadId={UPLOAD}&x-id=GetPart"),
    ] {
        let a = o.exchange(&request("GET", &target, &[]));
        assert_eq!(
            (a.status.as_str(), a.text()),
            ("HTTP/1.1 200 OK", "part1"),
            "{target}"
        );
        assert_eq!(
            a.header("x-amz-multipart-upload-status"),
            Some("IN_PROGRESS")
        );
    }
    for number in ["1abc", "", "0", "10001"] {
        let target = format!("/big?part&partNumber={number}&uploadId={UPLOAD}");
        let a = o.exchange(&request("GET", &target, &[]));
        assert_eq!(a.status, "HTTP/1.1 400 Bad Request", "{target}");
        assert_eq!(code(&a), "InvalidArgument", "{target}");
    }
}

#[test]
fn an_upload_is_known_by_its_key_and_id_together() {
    let mut o = Origin::new(2);
    let _: Vec<(u32, String)> = upload_with(&mut o, &[1]);
    let read = o.exchange(&request(
        "GET",
        &format!("/other?part&partNumber=1&uploadId={UPLOAD}"),
        &[],
    ));
    assert!(read.status.starts_with("HTTP/1.1 404 "), "{}", read.status);
    assert_eq!(code(&read), "NoSuchUpload");
    let put = o.exchange(&with_body(
        "PUT",
        &format!("/other?partNumber=2&uploadId={UPLOAD}"),
        &[],
        b"part2",
    ));
    assert!(put.status.starts_with("HTTP/1.1 404 "), "{}", put.status);
    assert_eq!(code(&put), "NoSuchUpload");
}

#[test]
fn no_part_of_an_upload_completed_from_parts_not_numbered_in_turn_is_served() {
    let mut o = Origin::new(3);
    let tags = upload_with(&mut o, &[1, 3]);
    complete(&mut o, &tags);
    assert_eq!(o.server().object("/big"), Some(&b"part1part3"[..]));
    for n in 1..=3 {
        let target = format!("/big?part&partNumber={n}&uploadId={UPLOAD}");
        let a = o.exchange(&request("GET", &target, &[]));
        assert_eq!(a.status, "HTTP/1.1 405 Method Not Allowed", "{target}");
        assert_eq!(code(&a), "UnsupportedOperation", "{target}");
        assert_eq!(a.header("x-amz-multipart-upload-status"), None);
    }
}

#[test]
fn a_range_that_ends_before_it_starts_is_ignored_as_on_an_object() {
    let mut o = Origin::new(4);
    let tags = upload_with(&mut o, &[1, 2]);
    let ranges = [
        ("bytes=3-1", "200 OK", "part1"),
        ("bytes=9-1", "200 OK", "part1"),
    ];
    for completed in [false, true] {
        if completed {
            complete(&mut o, &tags);
        }
        let target = format!("/big?part&partNumber=1&uploadId={UPLOAD}");
        for (range, status, body) in ranges {
            let a = o.exchange(&request("GET", &target, &[&format!("Range: {range}")]));
            let got = (a.status.as_str(), a.text());
            assert_eq!(got, (&*format!("HTTP/1.1 {status}"), body), "{range}");
        }
        let past = o.exchange(&request("GET", &target, &["Range: bytes=9-12"]));
        assert_eq!(past.status, "HTTP/1.1 416 Requested Range Not Satisfiable");
    }
}

#[test]
fn conditions_and_a_version_id_are_refused() {
    let mut o = Origin::new(5);
    let tags = upload_with(&mut o, &[1]);
    let tag = format!("If-Match: \"{}\"", tags[0].1);
    let none = format!("If-None-Match: \"{}\"", tags[0].1);
    let plain = format!("/big?part&partNumber=1&uploadId={UPLOAD}");
    let versioned = format!("{plain}&versionId=sim-v1");
    for completed in [false, true] {
        if completed {
            complete(&mut o, &tags);
        }
        for (target, header, message) in [
            (&plain, tag.as_str(), "if-match header is not supported"),
            (
                &plain,
                none.as_str(),
                "if-none-match header is not supported",
            ),
            (&versioned, "", "versionId query parameter is not supported"),
        ] {
            let headers: Vec<&str> = [header].into_iter().filter(|h| !h.is_empty()).collect();
            let a = o.exchange(&request("GET", target, &headers));
            assert_eq!(a.status, "HTTP/1.1 400 Bad Request", "{message}");
            assert_eq!(code(&a), "InvalidArgument", "{message}");
            assert!(a.text().contains(message), "{}", a.text());
        }
    }
}
