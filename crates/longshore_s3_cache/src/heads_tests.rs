// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Which header lines describe an object, which go where, and how they
//! are kept.

use super::{describing, fields, lines, passed, put, relayed, sent_with, Sent};

#[test]
fn transport_and_one_answers_lines_describe_nothing() {
    for name in [
        "Date",
        "server",
        "ETag",
        "Content-Length",
        "x-amz-request-id",
    ] {
        assert!(!describing(name.as_bytes()), "{name}");
    }
    for name in [
        "Content-Type",
        "Last-Modified",
        "x-amz-meta-a",
        "x-amz-version-id",
        "x-amz-server-side-encryption",
        "x-amz-checksum-crc64nvme",
        "x-amz-restore",
        "Cache-Control",
    ] {
        assert!(describing(name.as_bytes()), "{name}");
    }
}

#[test]
fn a_write_carries_all_but_its_hop_and_its_signature() {
    for name in [
        "Authorization",
        "Host",
        "X-Amz-Date",
        "Expect",
        "Proxy-Foo",
        "TE",
    ] {
        assert!(!relayed(name.as_bytes()), "{name}");
    }
    for name in ["If-Match", "x-amz-meta-a", "Content-MD5", "x-amz-tagging"] {
        assert!(relayed(name.as_bytes()), "{name}");
    }
    assert!(passed(b"x-amz-request-id") && passed(b"ETag"));
    assert!(!passed(b"Content-Length") && !passed(b"Transfer-Encoding"));
}

#[test]
fn checksums_go_only_with_the_whole_object_asked_for_and_a_304_says_little() {
    let sum = b"x-amz-checksum-crc32";
    assert!(sent_with(sum, Sent::Whole { checksums: true }));
    assert!(!sent_with(sum, Sent::Whole { checksums: false }));
    assert!(!sent_with(sum, Sent::Partial));
    assert!(sent_with(b"Content-Type", Sent::Partial));
    assert!(!sent_with(b"Content-Type", Sent::NotModified));
    assert!(!sent_with(b"x-amz-meta-a", Sent::NotModified));
    for name in [
        "Last-Modified",
        "Cache-Control",
        "x-amz-server-side-encryption",
    ] {
        assert!(sent_with(name.as_bytes(), Sent::NotModified), "{name}");
    }
}

#[test]
fn lines_are_kept_as_they_go_on_the_wire_and_read_back() {
    let mut room = [0u8; 64];
    let given: [(&[u8], &[u8]); 2] = [(b"Content-Type", b"a/b"), (b"x-amz-meta-k", b"v 1")];
    let len = put(&mut room, given).unwrap();
    assert_eq!(&room[..len], b"Content-Type: a/b\r\nx-amz-meta-k: v 1\r\n");
    assert!(lines(&room[..len]).eq(given));
    // What does not fit, or is no header, is not kept at all.
    assert_eq!(put(&mut room[..20], given), None);
    assert_eq!(put(&mut room, [(&b"a b"[..], &b"v"[..])]), None);
    assert_eq!(put(&mut room, [(&b"a"[..], &b"v\r\nX: y"[..])]), None);
}

#[test]
fn a_heads_fields_are_its_lines_after_the_start_line() {
    let head = b"PUT /k HTTP/1.1\r\nA: 1\r\nB:2 \r\n\r\nbody: no";
    let got: Vec<_> = fields(head).collect();
    assert_eq!(got, [(&b"A"[..], &b"1"[..]), (&b"B"[..], &b"2"[..])]);
}
