// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The bytes a read asks for, from its `Range` header (RFC 9110,
//! section 14), and what they are of an object of a given size.
//!
//! One range of bytes is served. A header the cache cannot read, a unit
//! other than `bytes`, or several ranges, are read as no header at all:
//! the whole object, answered 200, which is what RFC 9110 lets a server
//! that ignores the header answer, and what S3 answers to several ranges.

use longshore_http_client::head::Fields;

/// The bytes a read asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Range {
    /// All of them: no range, or one the cache ignores.
    Whole,
    /// `bytes=a-`: from byte `a` to the end.
    From(u64),
    /// `bytes=a-b`: bytes `a` to `b`, both included; `a <= b`.
    Span(u64, u64),
    /// `bytes=-n`: the last `n` bytes.
    Suffix(u64),
}

/// What a range is of an object of a given size.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Resolved {
    /// The whole object, answered 200.
    Whole,
    /// Bytes `first` to `last`, both included and within the object,
    /// answered 206.
    Part { first: u64, last: u64 },
    /// None of the object's bytes: 416.
    Unsatisfiable,
}

impl Range {
    /// The range the request of `fields`, parsed from `buf`, asks for:
    /// its one `Range` header read by [`Range::parse`]. Several `Range`
    /// lines, as several ranges, are the whole object.
    pub(crate) fn of(fields: &Fields, buf: &[u8]) -> Range {
        let mut lines = fields.headers(buf, "range");
        match (lines.next(), lines.next()) {
            (Some(value), None) => Range::parse(value),
            (None | Some(_), _) => Range::Whole,
        }
    }

    /// The range a `Range` header's value asks for: `bytes=a-b`,
    /// `bytes=a-` or `bytes=-n`, the unit in any case, with whitespace
    /// after the `=` and around the commas of a list, and empty elements
    /// of the list, as RFC 9110 allows. Anything else is
    /// [`Range::Whole`]. A number too large for a `u64` is taken as the
    /// largest: a start past any object's end, an end or a suffix
    /// beyond it.
    pub(crate) fn parse(value: &[u8]) -> Range {
        let Some(eq) = value.iter().position(|b| *b == b'=') else {
            return Range::Whole;
        };
        if !value[..eq].eq_ignore_ascii_case(b"bytes") {
            return Range::Whole;
        }
        let mut one = None;
        for spec in value[eq + 1..].split(|b| *b == b',') {
            let spec = spec.trim_ascii();
            if spec.is_empty() {
                continue;
            }
            match (one, spec_of(spec)) {
                (None, Some(range)) => one = Some(range),
                (Some(_), _) | (None, None) => return Range::Whole,
            }
        }
        one.unwrap_or(Range::Whole)
    }

    /// What the range is of an object of `size` bytes. A span past the
    /// end is cut at it, and a suffix longer than the object is all of
    /// it, answered 206 as any range is; a start at or past the end, a
    /// suffix of none, and any range of an empty object are
    /// unsatisfiable, as S3 answers 416 to each.
    pub(crate) fn resolve(self, size: u64) -> Resolved {
        let (first, last) = match self {
            Range::Whole => return Resolved::Whole,
            Range::From(first) => (first, u64::MAX),
            Range::Span(first, last) => (first, last),
            Range::Suffix(0) => return Resolved::Unsatisfiable,
            Range::Suffix(n) => (size.saturating_sub(n), u64::MAX),
        };
        if first >= size {
            return Resolved::Unsatisfiable;
        }
        Resolved::Part {
            first,
            last: last.min(size - 1),
        }
    }
}

/// One range of a list: `a-b`, `a-` or `-n`. None if it is malformed, or
/// ends before it starts.
fn spec_of(spec: &[u8]) -> Option<Range> {
    let dash = spec.iter().position(|b| *b == b'-')?;
    let (first, last) = (&spec[..dash], &spec[dash + 1..]);
    match (first.is_empty(), last.is_empty()) {
        (true, true) => None,
        (true, false) => Some(Range::Suffix(number(last)?)),
        (false, true) => Some(Range::From(number(first)?)),
        (false, false) => {
            let (a, b) = (number(first)?, number(last)?);
            (a <= b).then_some(Range::Span(a, b))
        }
    }
}

/// A decimal number, taken as `u64::MAX` if it is larger. None if it is
/// not all digits.
fn number(digits: &[u8]) -> Option<u64> {
    digits.iter().try_fold(0u64, |n, d| {
        let d = d.checked_sub(b'0').filter(|d| *d < 10)?;
        Some(n.saturating_mul(10).saturating_add(u64::from(d)))
    })
}

#[cfg(test)]
#[path = "range_tests.rs"]
mod tests;
