// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property tests (Hegel) for the `Content-Range` reader:
//! what a store writes is read back as it was, and nothing else is.

use hegel::generators as gs;
use hegel::TestCase;
use longshore_s3::report::ContentRange;

fn number(tc: &TestCase) -> u64 {
    if tc.draw(gs::booleans()) {
        tc.draw(gs::integers::<u64>())
    } else {
        tc.draw(gs::integers::<u64>().max_value(1000))
    }
}

/// A range is read exactly when it keeps `first <= last < size`, and
/// one read is read again the same from a form with other digits.
#[hegel::test]
fn a_content_range_is_read_only_when_it_is_one(tc: TestCase) {
    let (first, last) = (number(&tc), number(&tc));
    let size = tc.draw(gs::booleans()).then(|| number(&tc));
    let told = match size {
        Some(n) => format!("bytes {first}-{last}/{n}"),
        None => format!("bytes {first}-{last}/*"),
    };
    let read = ContentRange::parse(told.as_bytes());
    let valid = first <= last && size.is_none_or(|n| last < n);
    assert_eq!(read.is_some(), valid, "{told}");
    // Leading zeros are digits too; a sign, a space or a hex digit is not.
    let padded = told.replacen("bytes ", "bytes 00", 1);
    assert_eq!(ContentRange::parse(padded.as_bytes()), read, "{padded}");
    let at = tc.draw(gs::integers::<usize>().min_value(6).max_value(told.len()));
    let wrong = tc.draw(gs::sampled_from(vec!['+', ' ', 'a', '-', '/']));
    let mut spoiled = told.clone();
    spoiled.insert(at, wrong);
    if let Some(r) = ContentRange::parse(spoiled.as_bytes()) {
        // Only a `-` or `/` put where one already stands can read as a
        // range, and then not as this one.
        assert!(matches!(wrong, '-' | '/') && Some(r) != read, "{spoiled}");
    }
}
