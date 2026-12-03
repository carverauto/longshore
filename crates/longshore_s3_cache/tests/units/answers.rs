// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The answers the cache writes itself, byte for byte, and read back as a
//! client would read them.

use crate::bench::{denied_closing, Bench, BAD, DENIED, DENIED_BODY, GET};
use longshore_http_client::head::parse_response;
use longshore_s3_cache::HEAD_MIN;

/// The status, the header fields a client acts on, and the body.
fn read(answer: &str) -> (u16, Option<u64>, bool, Option<String>, String) {
    let bytes = answer.as_bytes();
    let head = parse_response(bytes, bytes.len() + 1).unwrap().unwrap();
    let f = head.fields();
    let field = |name| {
        f.header(bytes, name)
            .map(|v| String::from_utf8_lossy(v).into_owned())
    };
    assert_eq!(field("content-type").as_deref(), Some("application/xml"));
    (
        head.status(),
        f.content_length(),
        f.close(),
        field("retry-after"),
        answer[f.head_len()..].to_string(),
    )
}

#[test]
fn a_request_for_a_bucket_the_cache_does_not_know_is_denied_in_s3s_form() {
    let mut b = Bench::connected(1);
    let answer = b.exchange(0, GET);
    assert_eq!(answer, DENIED);
    let (status, length, close, retry, body) = read(&answer);
    assert_eq!((status, close, retry.as_deref()), (403, false, None));
    assert_eq!(length, Some(body.len() as u64));
    assert!(body.contains("<Code>AccessDenied</Code>"), "{body}");
}

#[test]
fn a_request_that_asks_to_close_is_told_the_connection_closes() {
    let mut b = Bench::connected(1);
    let request = b"GET /k HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n";
    let answer = b.exchange(0, request);
    assert_eq!(answer, denied_closing());
    let (status, length, close, _, body) = read(&answer);
    assert_eq!(
        (status, close, length),
        (403, true, Some(body.len() as u64))
    );
}

#[test]
fn the_answer_to_a_head_has_no_body_but_says_its_length() {
    let mut b = Bench::connected(1);
    let answer = b.exchange(0, b"HEAD /k HTTP/1.1\r\nHost: h\r\n\r\n");
    let (status, length, close, retry, body) = read(&answer);
    assert_eq!((status, close, retry.as_deref()), (403, false, None));
    assert_eq!((length, body.as_str()), (Some(DENIED_BODY as u64), ""));
    assert_eq!(answer, DENIED[..DENIED.len() - DENIED_BODY]);
    // Only `HEAD` itself is answered so.
    let mut other = Bench::connected(1);
    assert_eq!(other.exchange(0, b"HEADS /k HTTP/1.1\r\n\r\n"), DENIED);
}

#[test]
fn what_cannot_be_read_as_a_request_is_answered_400_and_closed() {
    let mut b = Bench::connected(1);
    let answer = b.exchange(0, b"this is not a request\r\n\r\n");
    assert_eq!(answer, BAD);
    let (status, length, close, retry, body) = read(&answer);
    assert_eq!((status, close, retry), (400, true, None));
    assert_eq!(length, Some(body.len() as u64));
    assert!(body.contains("<Code>BadRequest</Code>"), "{body}");
}

#[test]
fn every_answer_fits_the_smallest_buffer_a_cache_is_planned_with() {
    // The bench's buffers are the smallest a plan takes, so each answer
    // above was written into one. Every other answer is written into
    // one too, in `refusal_tests.rs`.
    for answer in [denied_closing().as_str(), BAD, DENIED] {
        assert!(answer.len() <= HEAD_MIN as usize, "{answer}");
    }
    assert_eq!(crate::bench::HEAD, HEAD_MIN);
}
