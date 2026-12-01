// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Every answer the cache writes itself, read back as a client reads it:
//! its status, its code, a length that is its body's, and room to spare
//! in the smallest buffer a cache is planned with.

use super::{write, Refusal};
use crate::request::RequestError;
use crate::HEAD_MIN;
use longshore_http_client::head::parse_response;

/// Every answer, with the status and code it carries.
const ALL: [(Refusal, u16, &str); 12] = [
    (Refusal::Busy, 503, "SlowDown"),
    (Refusal::Bad, 400, "BadRequest"),
    (Refusal::Denied, 403, "AccessDenied"),
    (Refusal::NoSuchKey, 404, "NoSuchKey"),
    (Refusal::Unsatisfiable { size: 0 }, 416, "InvalidRange"),
    (
        Refusal::Unsatisfiable { size: u64::MAX },
        416,
        "InvalidRange",
    ),
    (Refusal::PreconditionFailed, 412, "PreconditionFailed"),
    (Refusal::NotImplemented, 501, "NotImplemented"),
    (Refusal::TooLarge, 400, "EntityTooLarge"),
    (Refusal::LengthRequired, 411, "MissingContentLength"),
    (Refusal::Internal, 500, "InternalError"),
    (Refusal::Unavailable, 503, "ServiceUnavailable"),
];

fn written(what: Refusal, close: bool, bodiless: bool) -> String {
    let mut buf = [0u8; HEAD_MIN as usize];
    let n = write(&mut buf, what, close, bodiless) as usize;
    String::from_utf8(buf[..n].to_vec()).unwrap()
}

#[test]
fn every_answer_reads_back_with_its_status_code_and_length() {
    for (what, status, code) in ALL {
        for close in [false, true] {
            let answer = written(what, close, false);
            let bytes = answer.as_bytes();
            let head = parse_response(bytes, bytes.len() + 1).unwrap().unwrap();
            let f = head.fields();
            let body = &answer[f.head_len()..];
            assert_eq!(head.status(), status, "{what:?}");
            assert_eq!(f.content_length(), Some(body.len() as u64), "{what:?}");
            assert_eq!(f.close(), close, "{what:?}");
            assert_eq!(
                f.header(bytes, "content-type"),
                Some(&b"application/xml"[..])
            );
            assert!(body.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error>"));
            assert!(body.contains(&format!("<Code>{code}</Code>")), "{body}");
            let retry = f.header(bytes, "retry-after");
            assert_eq!(retry.is_some(), status == 503, "{what:?}");
            // The answer to a HEAD is the same head, with no body.
            assert_eq!(written(what, close, true), answer[..f.head_len()]);
        }
    }
}

#[test]
fn the_two_first_answers_are_as_they_were() {
    let busy = "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/xml\r\n\
                Content-Length: 126\r\nRetry-After: 1\r\n\r\n";
    assert_eq!(written(Refusal::Busy, false, true), busy);
    let bad = "HTTP/1.1 400 Bad Request\r\nContent-Type: application/xml\r\n\
               Content-Length: 126\r\nConnection: close\r\n\r\n";
    assert_eq!(written(Refusal::Bad, true, true), bad);
}

#[test]
fn a_range_not_satisfiable_says_the_size() {
    for size in [0, 1000, u64::MAX] {
        let answer = written(Refusal::Unsatisfiable { size }, false, false);
        let bytes = answer.as_bytes();
        let head = parse_response(bytes, bytes.len() + 1).unwrap().unwrap();
        let range = head.fields().header(bytes, "content-range");
        assert_eq!(range, Some(format!("bytes */{size}").as_bytes()));
    }
}

#[test]
fn every_answer_fits_the_smallest_buffer_with_room_to_spare() {
    let longest = ALL
        .iter()
        .map(|(what, ..)| written(*what, true, false).len())
        .max()
        .unwrap();
    assert!(longest <= HEAD_MIN as usize / 2, "{longest} bytes");
}

#[test]
fn a_request_that_names_nothing_is_refused_as_s3_would() {
    let refused = |e| Refusal::from(e);
    assert_eq!(refused(RequestError::Presigned), Refusal::NotImplemented);
    assert_eq!(refused(RequestError::AwsChunked), Refusal::NotImplemented);
    assert_eq!(refused(RequestError::NoBucket), Refusal::Denied);
    for e in [
        RequestError::BadTarget,
        RequestError::NoKey,
        RequestError::KeyTooLong,
        RequestError::BadKey,
        RequestError::BadArgument,
    ] {
        assert_eq!(refused(e), Refusal::Bad, "{e:?}");
    }
}
