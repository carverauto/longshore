// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Object queries: the parameters S3 serves on the object itself, in any
//! order; the `response-*` overrides; `partNumber`; the `NoSuchKey`
//! document of a missing key; and the keys a batch erase refuses.

use super::origin::*;

const XML: &str = "Content-Type: application/xml";

#[test]
fn object_query_parameters_in_any_order_name_the_object() {
    let mut o = Origin::new(1);
    o.server().keep_versions();
    let put = o.exchange(&with_body("PUT", "/k?x-id=PutObject", &[], b"hello"));
    let tag = put.header("ETag").unwrap().to_owned();
    assert_eq!(put.status, "HTTP/1.1 200 OK");
    assert_eq!(
        put.lines,
        [
            "Content-Length: 0",
            &format!("ETag: {tag}"),
            "x-amz-version-id: sim-v1",
            &request_id(1)
        ]
    );
    assert_eq!(o.server().object("/k"), Some(&b"hello"[..]));
    for target in [
        "/k?versionId=sim-v1",
        "/k?x-id=GetObject&versionId=sim-v1",
        "/k?versionId=sim%2Dv1&x-id=GetObject",
        "/k?x-id=GetObject",
    ] {
        let a = o.exchange(&request("GET", target, &[]));
        assert_eq!(
            (a.status.as_str(), a.text()),
            ("HTTP/1.1 200 OK", "hello"),
            "{target}"
        );
    }
    let other = o.exchange(&request("GET", "/k?x-id=GetObject&versionId=sim-v2", &[]));
    assert_eq!(other.status, "HTTP/1.1 404 Not Found");
    // A parameter S3 does not serve on the object: the whole target names
    // what is stored, and nothing is.
    let acl = o.exchange(&request("GET", "/k?acl", &[]));
    assert_eq!(acl.status, "HTTP/1.1 404 Not Found");
    assert_eq!(acl.text(), no_such_key("k"));
    let delete = o.exchange(&request(
        "DELETE",
        "/k?versionId=sim-v1&x-id=DeleteObject",
        &[],
    ));
    assert_eq!(delete.status, "HTTP/1.1 204 No Content");
    assert_eq!(
        delete.lines,
        [
            "Content-Length: 0",
            "x-amz-version-id: sim-v1",
            &request_id(8)
        ]
    );
    assert_eq!(o.server().object("/k"), None);
}

#[test]
fn multipart_queries_still_name_the_upload_and_its_parts() {
    let mut o = Origin::new(2);
    let begun = o.exchange(&request("POST", "/big?uploads=", &[]));
    assert!(begun.text().contains("<UploadId>sim-upload-1</UploadId>"));
    let part = o.exchange(&with_body(
        "PUT",
        "/big?partNumber=1&uploadId=sim-upload-1",
        &[],
        b"part",
    ));
    assert_eq!(part.status, "HTTP/1.1 200 OK");
    assert_eq!(o.server().object("/big"), None, "a part is not the object");
    let tag = part.header("ETag").unwrap().trim_matches('"').to_owned();
    let list = format!(
        "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>\
         <ETag>&quot;{tag}&quot;</ETag></Part></CompleteMultipartUpload>"
    );
    let done = o.exchange(&with_body(
        "POST",
        "/big?uploadId=sim-upload-1",
        &[],
        list.as_bytes(),
    ));
    assert_eq!(done.status, "HTTP/1.1 200 OK");
    assert_eq!(o.server().object("/big"), Some(&b"part"[..]));
}

#[test]
fn response_overrides_replace_the_lines_they_name_or_follow_them() {
    let mut o = Origin::new(3);
    let headers = [
        "Content-Type: text/plain",
        "Cache-Control: max-age=60",
        "x-amz-meta-a: 1",
    ];
    let put = o.exchange(&with_body("PUT", "/k", &headers, b"hello"));
    let tag = put.header("ETag").unwrap().to_owned();
    let target = "/k?response-content-type=application%2Fjson&response-cache-control=no-cache\
                  &response-content-language=de\
                  &response-content-disposition=attachment%3B%20filename%3D%22a.txt%22";
    let expected = |n| {
        [
            "Content-Length: 5".to_owned(),
            format!("ETag: {tag}"),
            LAST_MODIFIED.to_owned(),
            "Content-Type: application/json".to_owned(),
            "Cache-Control: no-cache".to_owned(),
            "x-amz-meta-a: 1".to_owned(),
            "Content-Language: de".to_owned(),
            "Content-Disposition: attachment; filename=\"a.txt\"".to_owned(),
            request_id(n),
        ]
    };
    let get = o.exchange(&request("GET", target, &[]));
    assert_eq!(
        (get.status.as_str(), get.text()),
        ("HTTP/1.1 200 OK", "hello")
    );
    assert_eq!(get.lines, expected(2));
    let head = o.exchange(&request("HEAD", target, &[]));
    assert_eq!(
        (head.status.as_str(), head.body.len()),
        ("HTTP/1.1 200 OK", 0)
    );
    assert_eq!(head.lines, expected(3));
    // A plain read carries the object's own lines.
    let plain = o.exchange(&request("GET", "/k", &[]));
    assert_eq!(
        plain.lines,
        [
            "Content-Length: 5",
            &format!("ETag: {tag}"),
            LAST_MODIFIED,
            "Content-Type: text/plain",
            "Cache-Control: max-age=60",
            "x-amz-meta-a: 1",
            &request_id(4)
        ]
    );
    // No override on an answer that does not serve the object.
    let missing = o.exchange(&request("GET", "/gone?response-content-type=a%2Fb", &[]));
    assert_eq!(missing.status, "HTTP/1.1 404 Not Found");
    let len = no_such_key("gone").len();
    assert_eq!(missing.lines, [&format!("Content-Length: {len}"), XML]);
}

#[test]
fn an_override_no_header_can_carry_is_refused() {
    let mut o = Origin::new(4);
    let _: Answer = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let a = o.exchange(&request("GET", "/k?response-content-type=a%0D%0Ab", &[]));
    let doc = error_document(
        "InvalidArgument",
        "Header value cannot be represented using ISO-8859-1.",
        "",
    );
    assert_eq!(a.status, "HTTP/1.1 400 Bad Request");
    assert_eq!(a.lines, [&format!("Content-Length: {}", doc.len()), XML]);
    assert_eq!(a.text(), doc);
}

#[test]
fn the_first_part_is_the_whole_object_and_there_is_no_other() {
    let mut o = Origin::new(5);
    let put = o.exchange(&with_body("PUT", "/k", &[], b"hello"));
    let tag = put.header("ETag").unwrap().to_owned();
    for (n, method) in [(2, "GET"), (3, "HEAD")] {
        let a = o.exchange(&request(method, "/k?partNumber=1", &[]));
        assert_eq!(a.status, "HTTP/1.1 206 Partial Content", "{method}");
        assert_eq!(
            a.lines,
            [
                "Content-Length: 5",
                &format!("ETag: {tag}"),
                LAST_MODIFIED,
                "Content-Range: bytes 0-4/5",
                &request_id(n)
            ]
        );
        assert_eq!(a.body, if method == "GET" { &b"hello"[..] } else { b"" });
    }
    let refusals = [
        (
            request("GET", "/k?partNumber=2", &[]),
            "HTTP/1.1 416 Requested Range Not Satisfiable",
            error_document(
                "InvalidPartNumber",
                "The requested partnumber is not satisfiable",
                "",
            ),
        ),
        (
            request("GET", "/k?partNumber=1", &["Range: bytes=0-1"]),
            "HTTP/1.1 400 Bad Request",
            error_document(
                "InvalidRequest",
                "Cannot specify both Range header and partNumber query parameter",
                "",
            ),
        ),
        (
            request("GET", "/k?partNumber=one", &[]),
            "HTTP/1.1 400 Bad Request",
            error_document(
                "InvalidArgument",
                "Part number must be an integer between 1 and 10000, inclusive",
                "",
            ),
        ),
    ];
    for (req, status, doc) in refusals {
        let a = o.exchange(&req);
        assert_eq!(a.status, status);
        assert_eq!(a.lines, [&format!("Content-Length: {}", doc.len()), XML]);
        assert_eq!(a.text(), doc);
    }
    let head = o.exchange(&request("HEAD", "/k?partNumber=2", &[]));
    assert_eq!(head.status, "HTTP/1.1 416 Requested Range Not Satisfiable");
    assert_eq!(
        (head.lines.as_slice(), head.body.len()),
        (&["Content-Length: 0".to_owned()][..], 0)
    );
}

#[test]
fn a_missing_key_is_named_in_s3s_document() {
    let mut o = Origin::new(6);
    let get = o.exchange(&request("GET", "/dir/a%20b%26%3C.txt", &[]));
    let doc = no_such_key("dir/a b&amp;&lt;.txt");
    assert_eq!(get.status, "HTTP/1.1 404 Not Found");
    assert_eq!(get.lines, [&format!("Content-Length: {}", doc.len()), XML]);
    assert_eq!(get.text(), doc);
    let head = o.exchange(&request("HEAD", "/dir/a%20b%26%3C.txt", &[]));
    assert_eq!(head.status, "HTTP/1.1 404 Not Found");
    assert_eq!(
        (head.lines.as_slice(), head.body.len()),
        (&["Content-Length: 0".to_owned()][..], 0)
    );
}

#[test]
fn a_key_a_batch_erase_refuses_is_named_escaped_however_long_it_was_sent() {
    let mut o = Origin::new(7);
    o.server().deny_erase("deny/");
    // Sixty references: three hundred bytes as sent, more than a key's
    // room, and sixty-five decoded.
    let sent = format!("deny/{}", "&#38;".repeat(60));
    let doc = format!(
        "<Delete><Object><Key>{sent}</Key></Object>\
         <Object><Key>deny/&lt;b></Key></Object></Delete>"
    );
    let erased = o.exchange(&with_body("POST", "/?delete=", &[], doc.as_bytes()));
    assert_eq!(erased.status, "HTTP/1.1 200 OK");
    let named = |key: &str| {
        format!(
            "<Error><Key>{key}</Key><Code>AccessDenied</Code>\
             <Message>Access Denied</Message></Error>"
        )
    };
    assert_eq!(
        erased.text(),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<DeleteResult>{}{}</DeleteResult>",
            named(&format!("deny/{}", "&amp;".repeat(60))),
            named("deny/&lt;b&gt;"),
        )
    );
}
