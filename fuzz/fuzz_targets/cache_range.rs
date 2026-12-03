// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! A `Range` header's value of any bytes, read and resolved as the cache
//! does: never a panic; a range read is read again the same from its
//! plain form; and what it resolves to lies within the object, is the
//! whole object only for no range, and is what a plain reading of RFC
//! 9110 selects.
//!
//! The first eight bytes are the object's size; the rest is the value.

use libfuzzer_sys::fuzz_target;

// Compiled straight from its source file; see fuzz/Cargo.toml.
#[allow(dead_code)]
#[path = "../../crates/longshore_s3_cache/src/range.rs"]
mod range;
use range::{Range, Resolved};

/// The first and last byte a range selects of `size`, as RFC 9110 says.
fn plainly(range: Range, size: u64) -> Option<(u64, u64)> {
    let (first, last) = match range {
        Range::Whole => (0, u64::MAX),
        Range::From(a) => (a, u64::MAX),
        Range::Span(a, b) => (a, b),
        Range::Suffix(n) if n > 0 => (size.saturating_sub(n), u64::MAX),
        Range::Suffix(_) => return None,
    };
    (first < size).then(|| (first, last.min(size - 1)))
}

fuzz_target!(|data: &[u8]| {
    let Some((size, value)) = data.split_first_chunk::<8>() else {
        return;
    };
    let size = u64::from_le_bytes(*size);
    let range = Range::parse(value);
    let plain = match range {
        Range::Whole => None,
        Range::From(a) => Some(format!("bytes={a}-")),
        Range::Span(a, b) => {
            assert!(a <= b);
            Some(format!("bytes={a}-{b}"))
        }
        Range::Suffix(n) => Some(format!("bytes=-{n}")),
    };
    if let Some(plain) = plain {
        assert_eq!(Range::parse(plain.as_bytes()), range);
    }
    for size in [0, 1, size, size % 4096, u64::MAX] {
        match (range, range.resolve(size)) {
            (Range::Whole, resolved) => assert_eq!(resolved, Resolved::Whole),
            (_, Resolved::Whole) => panic!("{range:?} resolved to the whole object"),
            (_, Resolved::Part { first, last }) => {
                assert!(first <= last && last < size);
                assert_eq!(plainly(range, size), Some((first, last)));
            }
            (_, Resolved::Unsatisfiable) => assert_eq!(plainly(range, size), None),
        }
    }
});
