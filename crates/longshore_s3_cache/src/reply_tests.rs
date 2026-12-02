// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The answers to relayed calls, read back as a client reads them: the
//! status, the fields, a length that is the body's, and the documents
//! with what they carry escaped.

use super::{write, Reply};
use crate::HEAD_MIN;
use longshore_http_client::head::parse_response;

/// `reply` written into the smallest buffer a cache is planned with, as
/// text, closing if `close`.
fn written(reply: &Reply<'_>, close: bool) -> String {
    let mut buf = [0u8; HEAD_MIN as usize];
    let n = write(&mut buf, reply, close).expect("it fits") as usize;
    String::from_utf8(buf[..n].to_vec()).unwrap()
}

/// The status of `text`, and its body, checked against its length.
fn read(text: &str) -> (u16, String) {
    let head = parse_response(text.as_bytes(), text.len())
        .unwrap()
        .expect("a whole head");
    let fields = head.fields();
    let body = &text[fields.head_len()..];
    if head.status() != 204 {
        assert_eq!(fields.content_length(), Some(body.len() as u64), "{text}");
    }
    (head.status(), body.to_string())
}

#[test]
fn a_stored_object_is_answered_200_with_its_etag() {
    let text = written(&Reply::Stored(Some(b"\"abc\"")), false);
    assert_eq!(read(&text), (200, String::new()));
    assert!(text.contains("\r\nETag: \"abc\"\r\n"), "{text}");
    let without = written(&Reply::Stored(None), true);
    assert!(!without.contains("ETag"), "{without}");
    assert!(without.contains("Connection: close\r\n"), "{without}");
}

#[test]
fn a_delete_is_answered_204_with_no_length() {
    let text = written(&Reply::NoContent, false);
    assert_eq!(text, "HTTP/1.1 204 No Content\r\n\r\n");
}

#[test]
fn a_refusal_carries_the_origins_status_and_code() {
    let reply = Reply::Refused {
        status: 403,
        code: Some(b"InvalidAccessKeyId"),
    };
    let (status, body) = read(&written(&reply, false));
    assert_eq!(status, 403);
    assert!(body.contains("<Code>InvalidAccessKeyId</Code>"), "{body}");
    let unnamed = Reply::Refused {
        status: 412,
        code: None,
    };
    let (_, named) = read(&written(&unnamed, false));
    assert!(named.contains("<Code>PreconditionFailed</Code>"), "{named}");
    let busy = written(
        &Reply::Refused {
            status: 503,
            code: Some(b"SlowDown"),
        },
        false,
    );
    assert!(busy.starts_with("HTTP/1.1 503 Service Unavailable\r\n"));
    assert!(busy.contains("Retry-After: 1\r\n"), "{busy}");
    let odd = written(
        &Reply::Refused {
            status: 507,
            code: Some(b"a<b"),
        },
        false,
    );
    assert!(odd.starts_with("HTTP/1.1 507 Error\r\n"), "{odd}");
    assert!(odd.contains("<Code>a&lt;b</Code>"), "{odd}");
}

#[test]
fn an_upload_begun_names_its_bucket_key_and_id_escaped() {
    let reply = Reply::Begun {
        bucket: b"bucket",
        key: b"a&b",
        upload: b"id\"1",
    };
    let (status, body) = read(&written(&reply, false));
    assert_eq!(status, 200);
    assert!(
        body.contains("<Bucket>bucket</Bucket><Key>a&amp;b</Key>"),
        "{body}"
    );
    assert!(body.contains("<UploadId>id&quot;1</UploadId>"), "{body}");
}

#[test]
fn a_key_too_long_for_the_buffer_is_left_out_of_the_document() {
    let key = [b'&'; 400];
    let reply = Reply::Completed {
        bucket: b"bucket",
        key: &key,
        etag: Some(b"\"e-2\""),
    };
    let (status, body) = read(&written(&reply, false));
    assert_eq!(status, 200);
    assert!(!body.contains("<Key>"), "{body}");
    assert!(body.contains("<ETag>&quot;e-2&quot;</ETag>"), "{body}");
}

#[test]
fn a_copy_and_a_listing_head_are_200() {
    let (status, body) = read(&written(&Reply::Copied(Some(b"\"c\"")), false));
    assert_eq!(status, 200);
    assert!(
        body.contains("<CopyObjectResult><ETag>&quot;c&quot;</ETag>"),
        "{body}"
    );
    let text = written(&Reply::Listing(1234), false);
    assert!(text.contains("Content-Length: 1234\r\n"), "{text}");
    assert!(text.ends_with("\r\n\r\n"), "the document follows: {text}");
}

#[test]
fn a_value_that_would_break_the_head_is_refused() {
    let mut buf = [0u8; HEAD_MIN as usize];
    assert_eq!(
        write(&mut buf, &Reply::Stored(Some(b"\"a\r\nX: y\"")), false),
        None
    );
}

#[test]
fn the_origins_lines_go_first_and_its_fields_take_the_place_of_the_caches() {
    use super::{write_said, Passed, Said};
    let lines = b"ETag: \"e\"\r\nx-amz-version-id: v1\r\nRetry-After: 5\r\n";
    let said = Said {
        lines,
        doc: Passed::No,
    };
    let mut buf = [0u8; HEAD_MIN as usize];
    let n = write_said(&mut buf, &Reply::Stored(Some(b"\"other\"")), &said, false).unwrap();
    assert_eq!(
        &buf[..n as usize],
        b"HTTP/1.1 200 OK\r\nETag: \"e\"\r\nx-amz-version-id: v1\r\nRetry-After: 5\r\n\
          Content-Length: 0\r\n\r\n"
    );
    let doc = b"<Error><Code>SlowDown</Code></Error>";
    let refused = Said {
        lines: b"Content-Type: application/xml\r\nRetry-After: 5\r\n",
        doc: Passed::Here(doc),
    };
    let reply = Reply::Refused {
        status: 503,
        code: None,
    };
    let len = write_said(&mut buf, &reply, &refused, false).unwrap();
    let text = String::from_utf8(buf[..len as usize].to_vec()).unwrap();
    assert_eq!(read(&text), (503, String::from_utf8(doc.to_vec()).unwrap()));
    assert_eq!(text.matches("Retry-After").count(), 1, "{text}");
    assert_eq!(text.matches("Content-Type").count(), 1, "{text}");
    let after = Said {
        lines: b"",
        doc: Passed::After(4000),
    };
    let head_len = write_said(&mut buf, &reply, &after, true).unwrap();
    let head = String::from_utf8(buf[..head_len as usize].to_vec()).unwrap();
    assert!(
        head.ends_with("Content-Length: 4000\r\nConnection: close\r\n\r\n"),
        "{head}"
    );
}
