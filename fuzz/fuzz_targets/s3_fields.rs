// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! The values of header fields the S3 store reads from a response,
//! any bytes: never a panic, and nothing read that would not be
//! written. A date parsed is the date its writer writes for that instant;
//! a `Content-Range` read is read again the same from its plain form and
//! keeps `first <= last < size`; a header found in a
//! head lies inside it.

use libfuzzer_sys::fuzz_target;
use longshore_s3::report::ContentRange;
use longshore_s3::stat::header_in;
use longshore_s3::time::{http_date, parse_http_date};

/// `part` is a slice of `whole`.
fn inside(part: &[u8], whole: &[u8]) -> bool {
    let (a, b) = (whole.as_ptr() as usize, part.as_ptr() as usize);
    b >= a && b + part.len() <= a + whole.len()
}

fn dates(data: &[u8]) {
    // A leap second is read as the second before it, so it alone is
    // written otherwise than it came; every other date is written back
    // byte for byte.
    if let Some(t) = parse_http_date(data) {
        let back = http_date(t);
        assert_eq!(parse_http_date(&back), Some(t));
        if &data[23..25] != b"60" {
            // The weekday is not checked when read: the rest is.
            assert_eq!(&back[5..], &data[5..], "{t}");
        }
    }
}

fn content_range(data: &[u8]) {
    if let Some(r) = ContentRange::parse(data) {
        let text = core::str::from_utf8(data).unwrap();
        let (range, size) = text["bytes ".len()..].split_once('/').unwrap();
        let (first, last) = range.split_once('-').unwrap();
        let (first, last): (u64, u64) = (first.parse().unwrap(), last.parse().unwrap());
        assert!(first <= last);
        let plain = match size {
            "*" => format!("bytes {first}-{last}/*"),
            size => {
                let size: u64 = size.parse().unwrap();
                assert!(last < size);
                format!("bytes {first}-{last}/{size}")
            }
        };
        assert_eq!(ContentRange::parse(plain.as_bytes()), Some(r));
    }
}

fuzz_target!(|data: &[u8]| {
    dates(data);
    content_range(data);
    for name in ["etag", "content-length", "x-amz-checksum-crc64nvme", ""] {
        if let Some(value) = header_in(data, name) {
            assert!(inside(value, data));
            assert_eq!(value, value.trim_ascii());
        }
    }
});
