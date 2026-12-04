// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The headers of a client's write that go on to the origin.

use super::{block_of, options_of, probe_of};
use crate::refusal::Refusal;
use longshore_s3::options::Options;

const HEAD: &[u8] = b"PUT /b/k HTTP/1.1\r\n\
Host: cache\r\n\
Authorization: AWS4-HMAC-SHA256 Credential=x\r\n\
X-Amz-Date: 20261201T000000Z\r\n\
x-amz-content-sha256: UNSIGNED-PAYLOAD\r\n\
Content-Length: 5\r\n\
Content-Type: text/plain\r\n\
Cache-Control: max-age=60\r\n\
x-amz-meta-a: one\r\n\
Connection: keep-alive\r\n\
Expect: 100-continue\r\n\
x-amz-meta-a: two\r\n\
If-Match: \"e\"\r\n\
x-amz-checksum-crc32: AAAAAA==\r\n\
Proxy-Authorization: x\r\n\
\r\n\
body!";

#[test]
fn every_end_to_end_header_goes_on_in_order_and_repeats_join() {
    let expected = Options::new()
        .header("content-type", "text/plain")
        .and_then(|o| o.header("cache-control", "max-age=60"))
        .and_then(|o| o.header("x-amz-meta-a", "one, two"))
        .and_then(|o| o.header("if-match", "\"e\""))
        .and_then(|o| o.header("x-amz-checksum-crc32", "AAAAAA=="))
        .unwrap();
    assert_eq!(options_of(HEAD), Ok(expected));
}

#[test]
fn a_head_with_nothing_to_carry_carries_nothing() {
    let head = b"DELETE /b/k HTTP/1.1\r\nHost: c\r\nContent-Length: 0\r\n\r\n";
    assert!(options_of(head).unwrap().is_empty());
}

#[test]
fn what_cannot_be_carried_whole_is_refused() {
    let long = "v".repeat(9000);
    let head = format!("PUT /b/k HTTP/1.1\r\nx-amz-meta-big: {long}\r\n\r\n");
    assert_eq!(options_of(head.as_bytes()), Err(Refusal::Bad));
    let odd = b"PUT /b/k HTTP/1.1\r\nx-amz-meta-x: \xff\r\n\r\n";
    assert_eq!(options_of(odd), Err(Refusal::Bad));
}

/// A client's `GetPart` of a part, with a range and a condition.
const GET_PART: &[u8] = b"GET /b/k?part&partNumber=1&uploadId=u HTTP/1.1\r\n\
Host: cache\r\n\
Range: bytes=5-9\r\n\
If-Match: \"e\"\r\n\
x-amz-expected-bucket-owner: 111122223333\r\n\
\r\n";

#[test]
fn a_get_parts_first_byte_carries_its_conditions_and_its_blocks_none() {
    // Its conditions go with the byte that stands for its HEAD, so that
    // the origin weighs them; its own range does not.
    let probe = Options::new()
        .forwarded("range", "bytes=0-0")
        .and_then(|o| o.header("if-match", "\"e\""))
        .and_then(|o| o.header("x-amz-expected-bucket-owner", "111122223333"))
        .unwrap();
    assert_eq!(probe_of(GET_PART, "bytes=0-0"), Ok(probe));
    // A block names no ETag of its own, and carries no condition.
    let block = Options::new()
        .forwarded("range", "bytes=0-9")
        .and_then(|o| o.header("x-amz-expected-bucket-owner", "111122223333"))
        .unwrap();
    assert_eq!(block_of(GET_PART, "bytes=0-9", None), Ok(block));
    let named = Options::new()
        .forwarded("range", "bytes=0-9")
        .and_then(|o| o.header("if-match", "\"t\""))
        .and_then(|o| o.header("x-amz-expected-bucket-owner", "111122223333"))
        .unwrap();
    assert_eq!(block_of(GET_PART, "bytes=0-9", Some("\"t\"")), Ok(named));
}
