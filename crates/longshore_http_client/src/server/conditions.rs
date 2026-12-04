// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The preconditions a request puts on an object (RFC 9110 §13.1), and
//! the order a read evaluates them in (§13.2.2).

use super::dates::imf_fixdate;
use super::describing::LAST_MODIFIED;

/// Room for a list of entity tags: one of up to 256 characters and its
/// quotes, or several shorter ones.
const TAGS_MAX: usize = 258;

/// A list of entity tags a request sent, and its length as sent: longer
/// than the room, it is kept only in part and matches nothing.
type Tags = ([u8; TAGS_MAX], usize);

/// The preconditions a request carried.
#[derive(Clone, Copy, Hash)]
pub(super) struct Conditions {
    if_match: Option<Tags>,
    if_none_match: Option<Tags>,
    /// Seconds since the epoch; a date that is not an IMF-fixdate is ignored.
    modified_since: Option<i64>,
    unmodified_since: Option<i64>,
}

/// What the preconditions make of a read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// Serve it.
    Proceed,
    /// 412 Precondition Failed.
    Failed,
    /// 304 Not Modified.
    NotModified,
}

impl Conditions {
    /// No preconditions.
    pub(super) const NONE: Conditions = Conditions {
        if_match: None,
        if_none_match: None,
        modified_since: None,
        unmodified_since: None,
    };

    /// Read the request's precondition headers.
    pub(super) fn read<'a>(header: impl Fn(&str) -> Option<&'a [u8]>) -> Conditions {
        let tags = |v: &[u8]| {
            let mut kept: Tags = ([0; TAGS_MAX], v.len());
            let n = v.len().min(TAGS_MAX);
            kept.0[..n].copy_from_slice(&v[..n]);
            kept
        };
        Conditions {
            if_match: header("if-match").map(tags),
            if_none_match: header("if-none-match").map(tags),
            modified_since: header("if-modified-since").and_then(imf_fixdate),
            unmodified_since: header("if-unmodified-since").and_then(imf_fixdate),
        }
    }

    /// Whether the request carried `If-None-Match`.
    pub(super) const fn has_if_none_match(&self) -> bool {
        self.if_none_match.is_some()
    }

    /// Whether the request carried `If-Match`.
    pub(super) const fn has_if_match(&self) -> bool {
        self.if_match.is_some()
    }

    /// Whether `If-Match`, if sent, holds for an object tagged `tag`.
    pub(super) fn if_match_holds(&self, tag: &[u8]) -> bool {
        self.if_match
            .is_none_or(|(list, len)| list.get(..len).is_some_and(|l| matches(l, tag, false)))
    }

    /// The preconditions of a read of an object tagged `tag`, in the
    /// order RFC 9110 §13.2.2 gives.
    pub(super) fn judge_read(&self, tag: &[u8]) -> Outcome {
        let modified = imf_fixdate(LAST_MODIFIED).unwrap_or(0);
        if self.if_match.is_some() {
            if !self.if_match_holds(tag) {
                return Outcome::Failed;
            }
        } else if self.unmodified_since.is_some_and(|at| modified > at) {
            return Outcome::Failed;
        }
        if let Some((list, len)) = &self.if_none_match {
            if list.get(..*len).is_some_and(|l| matches(l, tag, true)) {
                return Outcome::NotModified;
            }
        } else if self.modified_since.is_some_and(|at| modified <= at) {
            return Outcome::NotModified;
        }
        Outcome::Proceed
    }
}

/// An entity tag without its quotes, if it has them.
fn opaque(tag: &[u8]) -> &[u8] {
    let tag = tag.trim_ascii();
    tag.strip_prefix(b"\"")
        .and_then(|t| t.strip_suffix(b"\""))
        .unwrap_or(tag)
}

/// Whether the list of entity tags `list` matches `tag`, by weak
/// comparison or strong. `*` matches any tag, and a tag may be sent
/// without its quotes, as S3 accepts.
pub(super) fn matches(list: &[u8], tag: &[u8], weak: bool) -> bool {
    let ours = opaque(tag);
    list.trim_ascii() == b"*"
        || list.split(|b| *b == b',').any(|item| {
            let item = item.trim_ascii();
            match item.strip_prefix(b"W/") {
                Some(weak_tag) => weak && opaque(weak_tag) == ours,
                None => opaque(item) == ours,
            }
        })
}
