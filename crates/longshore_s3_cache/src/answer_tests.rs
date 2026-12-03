// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The heads of the answers to reads, byte for byte, and read back as a
//! client reads them.

use super::{content_range, decimal, write_read, ReadHead, ReadStatus, RANGE_MOST};
use longshore_http_client::head::parse_response;

const ETAG: &[u8] = b"\"0123456789abcdef0123456789abcdef\"";

fn head(status: ReadStatus, length: u64, range: Option<(u64, u64, u64)>) -> ReadHead<'static> {
    ReadHead {
        status,
        etag: ETAG,
        length,
        range,
        heads: b"",
        checksums: false,
        close: false,
    }
}

fn written(head: &ReadHead<'_>) -> String {
    let mut buf = [0u8; 1024];
    let n = write_read(&mut buf, head).unwrap();
    String::from_utf8(buf[..n].to_vec()).unwrap()
}

/// The status and the fields a client acts on, read back.
fn read(answer: &str) -> (u16, Option<u64>, Option<String>, Option<String>, bool) {
    let bytes = answer.as_bytes();
    let parsed = parse_response(bytes, bytes.len() + 1).unwrap().unwrap();
    let f = parsed.fields();
    let field = |name| {
        f.header(bytes, name)
            .map(|v| String::from_utf8_lossy(v).into_owned())
    };
    assert_eq!(f.head_len(), bytes.len(), "the head is all of it");
    (
        parsed.status(),
        f.content_length(),
        field("content-range"),
        field("etag"),
        f.close(),
    )
}

#[test]
fn a_whole_object_is_200_with_its_length_and_etag() {
    let answer = written(&head(ReadStatus::Ok, 1000, None));
    assert_eq!(
        answer,
        "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nAccept-Ranges: bytes\r\n\
         ETag: \"0123456789abcdef0123456789abcdef\"\r\n\r\n"
    );
    let etag = String::from_utf8(ETAG.to_vec()).unwrap();
    assert_eq!(read(&answer), (200, Some(1000), None, Some(etag), false));
}

#[test]
fn a_range_is_206_with_its_content_range() {
    let answer = written(&head(ReadStatus::Partial, 100, Some((100, 199, 1000))));
    let (status, length, range, _, _) = read(&answer);
    assert_eq!((status, length), (206, Some(100)));
    assert_eq!(range.as_deref(), Some("bytes 100-199/1000"));
    // A range on a 200 is not written.
    let whole = written(&head(ReadStatus::Ok, 1000, Some((100, 199, 1000))));
    assert_eq!(read(&whole).2, None);
}

#[test]
fn a_206_that_does_not_add_up_is_not_written() {
    let mut buf = [0u8; 1024];
    for bad in [
        head(ReadStatus::Partial, 100, None),
        head(ReadStatus::Partial, 99, Some((100, 199, 1000))),
        head(ReadStatus::Partial, 100, Some((100, 199, 199))),
        head(ReadStatus::Partial, 1, Some((5, 4, 1000))),
    ] {
        assert_eq!(write_read(&mut buf, &bad), None, "{bad:?}");
    }
}

#[test]
fn not_modified_is_304_with_its_etag_and_no_length() {
    let answer = written(&head(ReadStatus::NotModified, 1000, None));
    assert_eq!(
        answer,
        "HTTP/1.1 304 Not Modified\r\nETag: \"0123456789abcdef0123456789abcdef\"\r\n\r\n"
    );
    assert_eq!(read(&answer).1, None);
}

#[test]
fn closing_is_said() {
    let closing = ReadHead {
        close: true,
        ..head(ReadStatus::Ok, 0, None)
    };
    let answer = written(&closing);
    assert!(answer.ends_with("Connection: close\r\n\r\n"), "{answer}");
    assert!(read(&answer).4);
}

#[test]
fn a_head_that_does_not_fit_or_an_etag_a_field_cannot_hold_is_not_written() {
    let whole = head(
        ReadStatus::Partial,
        1,
        Some((u64::MAX - 1, u64::MAX - 1, u64::MAX)),
    );
    let n = written(&whole).len();
    let mut buf = vec![0u8; n];
    assert_eq!(write_read(&mut buf, &whole), Some(n));
    assert_eq!(write_read(&mut buf[..n - 1], &whole), None);
    let mut room = [0u8; 1024];
    let bad = ReadHead {
        etag: b"\"a\r\nX-Injected: 1\"",
        ..head(ReadStatus::Ok, 0, None)
    };
    assert_eq!(write_read(&mut room, &bad), None);
}

#[test]
fn content_ranges_and_numbers_are_written_in_full() {
    let mut out = [0u8; RANGE_MOST];
    let longest = content_range(&mut out, Some((u64::MAX, u64::MAX)), u64::MAX);
    assert_eq!(longest.len(), RANGE_MOST);
    assert_eq!(content_range(&mut out, None, 0), b"bytes */0");
    let mut digits = [0u8; 20];
    assert_eq!(decimal(0, &mut digits), b"0");
    assert_eq!(decimal(1_000_007, &mut digits), b"1000007");
    assert_eq!(decimal(u64::MAX, &mut digits), b"18446744073709551615");
}

/// What describes an object, as a store keeps it.
const LINES: &[u8] = b"Last-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\nContent-Type: text/csv\r\n\
x-amz-meta-a: 1\r\nx-amz-checksum-crc32: 2PKHOQ==\r\nCache-Control: no-cache\r\n\
x-amz-server-side-encryption: AES256\r\n";

fn described(status: ReadStatus, checksums: bool) -> String {
    let range = (status == ReadStatus::Partial).then_some((0, 9, 1000));
    let length = if status == ReadStatus::Partial {
        10
    } else {
        1000
    };
    written(&ReadHead {
        heads: LINES,
        checksums,
        ..head(status, length, range)
    })
}

#[test]
fn every_line_that_describes_the_object_follows_the_etag_in_order() {
    let answer = described(ReadStatus::Ok, true);
    assert_eq!(
        answer,
        "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nAccept-Ranges: bytes\r\n\
         ETag: \"0123456789abcdef0123456789abcdef\"\r\n\
         Last-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\nContent-Type: text/csv\r\n\
         x-amz-meta-a: 1\r\nx-amz-checksum-crc32: 2PKHOQ==\r\nCache-Control: no-cache\r\n\
         x-amz-server-side-encryption: AES256\r\n\r\n"
    );
}

#[test]
fn checksums_go_with_the_whole_object_asked_for_them_only() {
    assert!(!described(ReadStatus::Ok, false).contains("x-amz-checksum-crc32"));
    let part = described(ReadStatus::Partial, true);
    assert!(!part.contains("x-amz-checksum-crc32"), "{part}");
    assert!(
        part.contains("Content-Type: text/csv\r\nx-amz-meta-a: 1\r\n"),
        "{part}"
    );
}

#[test]
fn a_304_carries_what_a_cache_updates_its_copy_with() {
    let answer = described(ReadStatus::NotModified, true);
    assert_eq!(
        answer,
        "HTTP/1.1 304 Not Modified\r\nETag: \"0123456789abcdef0123456789abcdef\"\r\n\
         Last-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\nCache-Control: no-cache\r\n\
         x-amz-server-side-encryption: AES256\r\n\r\n"
    );
}

#[test]
fn lines_that_do_not_fit_are_no_head_at_all() {
    let mut room = [0u8; 200];
    let full = ReadHead {
        heads: LINES,
        ..head(ReadStatus::Ok, 1000, None)
    };
    assert_eq!(write_read(&mut room, &full), None);
}
