// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The conditions of a read, `If-Match` and `If-None-Match`, against the
//! ETag the cache holds, in the order RFC 9110 (section 13.2.2) and S3
//! evaluate them.
//!
//! `If-Modified-Since` and `If-Unmodified-Since` are not read: the cache
//! keeps no modification time yet. A read that carries only them is
//! served; one that carries them with an ETag condition is decided by the
//! ETag, which is what S3 does when the two disagree in the ways that
//! matter most (`If-Match` true wins over `If-Unmodified-Since` false,
//! `If-None-Match` false over `If-Modified-Since` true).

use longshore_http_client::head::Fields;

/// What a read's conditions decide.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Verdict {
    /// Serve the object.
    Serve,
    /// 304: the client's copy is current.
    NotModified,
    /// 412: a precondition did not hold.
    Failed,
}

/// The verdict of the conditions of a GET or HEAD whose head is `fields`,
/// parsed from `buf`, on an object whose ETag is `etag`, as its header
/// carries it (quotes or none).
///
/// `If-Match` is compared strongly: a weak tag (`W/"..."`) never matches,
/// and when it fails the read is refused 412 before `If-None-Match` is
/// looked at. `If-None-Match` is compared weakly, and a match is 304 for
/// a GET and a HEAD alike. `*` matches any object, and the object is
/// there. A tag sent without its quotes is compared as if it had them,
/// as S3 accepts it. A header that lists no tag is ignored.
pub(crate) fn check(fields: &Fields, buf: &[u8], etag: &[u8]) -> Verdict {
    let held = Tag::of(etag);
    if matches(fields, buf, "if-match", held, true) == Some(false) {
        return Verdict::Failed;
    }
    if matches(fields, buf, "if-none-match", held, false) == Some(true) {
        return Verdict::NotModified;
    }
    Verdict::Serve
}

/// Whether a tag listed by any `name` header matches `held`, strongly if
/// `strong`. None if no `name` header lists a tag.
fn matches(fields: &Fields, buf: &[u8], name: &str, held: Tag<'_>, strong: bool) -> Option<bool> {
    let mut listed = false;
    for value in fields.headers(buf, name) {
        for element in Elements(value) {
            listed = true;
            let tag = Tag::of(element);
            let comparable = !strong || !(tag.weak || held.weak);
            if element == b"*" || (comparable && tag.opaque == held.opaque) {
                return Some(true);
            }
        }
    }
    listed.then_some(false)
}

/// An entity tag: whether it is weak, and what is between its quotes.
#[derive(Clone, Copy)]
struct Tag<'a> {
    weak: bool,
    opaque: &'a [u8],
}

impl Tag<'_> {
    /// The tag `bytes`: `W/` makes it weak, and its quotes, if it has
    /// both, are not part of it.
    fn of(bytes: &[u8]) -> Tag<'_> {
        let (weak, rest) = match bytes.strip_prefix(b"W/") {
            Some(rest) => (true, rest),
            None => (false, bytes),
        };
        let opaque = match rest {
            [b'"', inner @ .., b'"'] => inner,
            [..] => rest,
        };
        Tag { weak, opaque }
    }
}

/// The elements of a list header's value: split at commas outside quotes,
/// with the whitespace around them trimmed, and empty elements skipped.
struct Elements<'a>(&'a [u8]);

impl<'a> Iterator for Elements<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        loop {
            if self.0.is_empty() {
                return None;
            }
            let mut quoted = false;
            let end = self
                .0
                .iter()
                .position(|b| {
                    quoted ^= *b == b'"';
                    *b == b',' && !quoted
                })
                .unwrap_or(self.0.len());
            let element = self.0[..end].trim_ascii();
            self.0 = self.0.get(end + 1..).unwrap_or_default();
            if !element.is_empty() {
                return Some(element);
            }
        }
    }
}

#[cfg(test)]
#[path = "conditions_tests.rs"]
mod tests;
