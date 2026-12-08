// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! The values of header fields the S3 store reads from a response or a
//! request, any bytes: never a panic, and nothing read that would not be
//! written. A date parsed is the date its writer writes for that instant;
//! a `Content-Range` read is read again the same from its plain form and
//! keeps `first <= last < size`; an `Authorization` claim read is read
//! again the same from the form a signer writes; a header found in a
//! head lies inside it.

use libfuzzer_sys::fuzz_target;
use longshore_s3::report::ContentRange;
use longshore_s3::sigv4::verify::Claim;
use longshore_s3::stat::header_in;
use longshore_s3::time::{amz_date, http_date, parse_amz_date, parse_http_date};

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
    if let Some(t) = parse_amz_date(data) {
        let back = amz_date(t);
        assert_eq!(parse_amz_date(&back), Some(t));
        if &data[13..15] != b"60" {
            assert_eq!(&back[..], data, "{t}");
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

fn claim(data: &[u8]) {
    if let Ok(c) = Claim::parse(data) {
        for part in [c.access_key(), c.region(), c.service(), c.signed_headers()] {
            assert!(inside(part.as_bytes(), data));
        }
        let names: Vec<&str> = c.signed_headers().split(';').collect();
        assert!(
            names.windows(2).all(|w| w[0] < w[1]),
            "names sorted, each once"
        );
        assert!(c
            .signature()
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        let written = format!(
            "AWS4-HMAC-SHA256 Credential={}/{}/{}/{}/aws4_request, SignedHeaders={}, Signature={}",
            c.access_key(),
            core::str::from_utf8(c.date()).unwrap(),
            c.region(),
            c.service(),
            c.signed_headers(),
            core::str::from_utf8(c.signature()).unwrap(),
        );
        assert_eq!(Claim::parse(written.as_bytes()), Ok(c));
    }
}

fuzz_target!(|data: &[u8]| {
    dates(data);
    content_range(data);
    claim(data);
    for name in ["etag", "content-length", "x-amz-checksum-crc64nvme", ""] {
        if let Some(value) = header_in(data, name) {
            assert!(inside(value, data));
            assert_eq!(value, value.trim_ascii());
        }
    }
});
