// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Ranges read from their header and resolved against an object's size:
//! each case by hand, and by property against a model that counts the
//! bytes a range selects one by one.

use super::{Range, Resolved};
use hegel::generators as gs;
use hegel::TestCase;
use longshore_http_client::head::parse_request;

fn part(first: u64, last: u64) -> Resolved {
    Resolved::Part { first, last }
}

#[test]
fn the_three_forms_are_read() {
    assert_eq!(Range::parse(b"bytes=100-199"), Range::Span(100, 199));
    assert_eq!(Range::parse(b"bytes=100-"), Range::From(100));
    assert_eq!(Range::parse(b"bytes=-100"), Range::Suffix(100));
    assert_eq!(Range::parse(b"bytes=0-0"), Range::Span(0, 0));
    assert_eq!(Range::parse(b"Bytes=5-"), Range::From(5));
}

#[test]
fn whitespace_and_empty_elements_are_allowed_where_rfc_9110_allows_them() {
    assert_eq!(Range::parse(b"bytes= 1-2"), Range::Span(1, 2));
    assert_eq!(Range::parse(b"bytes=1-2 ,"), Range::Span(1, 2));
    assert_eq!(Range::parse(b"bytes=, ,\t1-2"), Range::Span(1, 2));
}

#[test]
fn what_is_malformed_or_several_is_the_whole_object() {
    for value in [
        &b""[..],
        b"bytes",
        b"bytes=",
        b"bytes=-",
        b"bytes=a-b",
        b"bytes=1 - 2",
        b"bytes=+1-2",
        b"bytes=2-1",
        b"bytes=1-2-3",
        b"bytes =1-2",
        b"items=1-2",
        b"bytes=1-2,3-4",
        b"bytes=1-2,x",
        b"bytes=0x1-2",
    ] {
        let shown = String::from_utf8_lossy(value);
        assert_eq!(Range::parse(value), Range::Whole, "{shown}");
    }
}

#[test]
fn numbers_too_large_are_the_largest() {
    let huge = b"bytes=99999999999999999999999-";
    assert_eq!(Range::parse(huge), Range::From(u64::MAX));
    assert_eq!(
        Range::parse(b"bytes=5-99999999999999999999999"),
        Range::Span(5, u64::MAX)
    );
    assert_eq!(
        Range::parse(b"bytes=-99999999999999999999999"),
        Range::Suffix(u64::MAX)
    );
    assert_eq!(Range::From(u64::MAX).resolve(10), Resolved::Unsatisfiable);
    assert_eq!(Range::Span(5, u64::MAX).resolve(10), part(5, 9));
    assert_eq!(Range::Suffix(u64::MAX).resolve(10), part(0, 9));
}

#[test]
fn a_range_resolves_as_s3_answers_it() {
    assert_eq!(Range::Whole.resolve(1000), Resolved::Whole);
    assert_eq!(Range::Whole.resolve(0), Resolved::Whole);
    assert_eq!(Range::Span(100, 199).resolve(1000), part(100, 199));
    // A span past the end is cut at it; one that starts there is not
    // satisfiable.
    assert_eq!(Range::Span(900, 2000).resolve(1000), part(900, 999));
    assert_eq!(
        Range::Span(1000, 2000).resolve(1000),
        Resolved::Unsatisfiable
    );
    assert_eq!(Range::From(999).resolve(1000), part(999, 999));
    assert_eq!(Range::From(0).resolve(1000), part(0, 999));
    assert_eq!(Range::From(1000).resolve(1000), Resolved::Unsatisfiable);
    // A suffix longer than the object is all of it; one of none is not
    // satisfiable.
    assert_eq!(Range::Suffix(100).resolve(1000), part(900, 999));
    assert_eq!(Range::Suffix(5000).resolve(1000), part(0, 999));
    assert_eq!(Range::Suffix(0).resolve(1000), Resolved::Unsatisfiable);
    // Of an empty object, no range is.
    for range in [Range::From(0), Range::Span(0, 0), Range::Suffix(1)] {
        assert_eq!(range.resolve(0), Resolved::Unsatisfiable, "{range:?}");
    }
}

#[test]
fn a_request_with_several_range_lines_asks_for_the_whole_object() {
    let read = |head: &str| {
        let buf = head.as_bytes();
        let parsed = parse_request(buf, 4096).unwrap().unwrap();
        Range::of(parsed.fields(), buf)
    };
    assert_eq!(
        read("GET /b/k HTTP/1.1\r\nRange: bytes=1-2\r\n\r\n"),
        Range::Span(1, 2)
    );
    assert_eq!(read("GET /b/k HTTP/1.1\r\n\r\n"), Range::Whole);
    let two = "GET /b/k HTTP/1.1\r\nRange: bytes=1-2\r\nrange: bytes=3-4\r\n\r\n";
    assert_eq!(read(two), Range::Whole);
}

/// The bytes of an object of `size` a range selects, counted one by one,
/// as RFC 9110 defines them; none for a range it does not satisfy.
fn model(range: Range, size: u64) -> Option<(u64, u64)> {
    let selected = |byte: u64| match range {
        Range::Whole => true,
        Range::From(a) => byte >= a,
        Range::Span(a, b) => byte >= a && byte <= b,
        Range::Suffix(n) => size - byte <= n,
    };
    let mut bytes = (0..size).filter(|b| selected(*b));
    let first = bytes.next()?;
    Some((first, bytes.next_back().unwrap_or(first)))
}

fn any_range(tc: &TestCase) -> Range {
    let n = |case: &TestCase| case.draw(gs::integers::<u64>().min_value(0).max_value(70));
    match tc.draw(gs::integers::<u8>().min_value(0).max_value(3)) {
        0 => Range::Whole,
        1 => Range::From(n(tc)),
        2 => {
            let (a, b) = (n(tc), n(tc));
            Range::Span(a.min(b), a.max(b))
        }
        _ => Range::Suffix(n(tc)),
    }
}

#[hegel::test(derandomize = true, database = None::<String>)]
fn a_range_resolves_to_the_bytes_a_model_counts(tc: TestCase) {
    let range = any_range(&tc);
    let size = tc.draw(gs::integers::<u64>().min_value(0).max_value(64));
    let resolved = range.resolve(size);
    match (range, model(range, size)) {
        (Range::Whole, _) => assert_eq!(resolved, Resolved::Whole),
        (_, None) => assert_eq!(resolved, Resolved::Unsatisfiable, "{range:?} of {size}"),
        (_, Some((first, last))) => assert_eq!(resolved, part(first, last), "{range:?} of {size}"),
    }
}

#[hegel::test(derandomize = true, database = None::<String>)]
fn a_range_written_out_is_read_back(tc: TestCase) {
    let range = any_range(&tc);
    let spaces = tc.draw(gs::sampled_from(vec!["", " ", "\t", " ,"]));
    let value = match range {
        Range::Whole => String::new(),
        Range::From(a) => format!("bytes={spaces}{a}-"),
        Range::Span(a, b) => format!("bytes={spaces}{a}-{b}"),
        Range::Suffix(n) => format!("bytes={spaces}-{n}"),
    };
    assert_eq!(Range::parse(value.as_bytes()), range, "{value}");
}
