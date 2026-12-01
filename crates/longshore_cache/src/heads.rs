// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The header lines a cache passes through whole: those that describe an
//! object, which it keeps and replays on every answer to a read, and
//! those a client's write carries end to end, which it relays.
//!
//! An object is described by every header of the origin's answer about
//! it but those of the transport and of the one answer: the date, the
//! server, the connection's, the body's length and range, the request's
//! ids, the ETag (kept beside them) and `Accept-Ranges` (which the cache
//! writes itself). They are kept in the order they came, as they go on
//! the wire: `name: value\r\n`, a line each. Where they do not fit
//! whole, nothing of the object is cached: the cache never trims.

/// What no object is described by: the transport's and one answer's.
const NOT_DESCRIBING: [&[u8]; 11] = [
    b"accept-ranges",
    b"connection",
    b"content-length",
    b"content-range",
    b"date",
    b"etag",
    b"keep-alive",
    b"server",
    b"transfer-encoding",
    b"x-amz-id-2",
    b"x-amz-request-id",
];

/// What a client's request carries for the hop to the cache, or the
/// cache sets itself on its own request to the origin, or a shard marks a
/// request it relays to the owner of its key with: never relayed.
const NOT_RELAYED: [&[u8]; 13] = [
    b"authorization",
    b"connection",
    b"content-length",
    b"expect",
    b"host",
    b"keep-alive",
    b"te",
    b"transfer-encoding",
    b"upgrade",
    b"x-amz-content-sha256",
    b"x-amz-date",
    b"x-amz-security-token",
    b"x-longshore-hop",
];

/// What belongs to one connection, or to one message's framing: not
/// passed on from the origin's answer to a call to its client's.
const HOP: [&[u8]; 7] = [
    b"connection",
    b"content-length",
    b"keep-alive",
    b"te",
    b"trailer",
    b"transfer-encoding",
    b"upgrade",
];

/// What a 304 carries of what describes an object: what a cache that
/// holds the object would update its copy with (RFC 9110 15.4.5), and
/// what S3 sends with it.
const NOT_MODIFIED: [&[u8]; 6] = [
    b"cache-control",
    b"content-location",
    b"expires",
    b"last-modified",
    b"vary",
    b"x-amz-version-id",
];

/// Whether `name` is one of `list`, whose names are in lower case.
fn one_of(list: &[&[u8]], name: &[u8]) -> bool {
    list.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// Whether `name` starts with `prefix`, in lower case, whatever its case.
fn starts(name: &[u8], prefix: &[u8]) -> bool {
    name.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// Whether a header named `name` describes the object an answer is of.
pub(crate) fn describing(name: &[u8]) -> bool {
    !one_of(&NOT_DESCRIBING, name)
}

/// Whether a header named `name` of a client's write goes on to the
/// origin with it.
pub(crate) fn relayed(name: &[u8]) -> bool {
    !one_of(&NOT_RELAYED, name) && !starts(name, b"proxy-")
}

/// Whether a header named `name` of the origin's answer to a call
/// relayed goes on to the client's answer.
pub(crate) fn passed(name: &[u8]) -> bool {
    !one_of(&HOP, name) && !starts(name, b"proxy-")
}

/// What an answer to a read is, as far as the lines it carries go.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Sent {
    /// The whole object, or its head; with its checksums if the client
    /// asked for them (`x-amz-checksum-mode: ENABLED`).
    Whole { checksums: bool },
    /// One range of it: no checksum of the whole goes with it.
    Partial,
    /// 304.
    NotModified,
}

/// Whether the kept line named `name` goes on an answer that is `sent`,
/// as S3 sends it.
pub(crate) fn sent_with(name: &[u8], sent: Sent) -> bool {
    let checksum = starts(name, b"x-amz-checksum-");
    match sent {
        Sent::Whole { checksums } => checksums || !checksum,
        Sent::Partial => !checksum,
        Sent::NotModified => {
            one_of(&NOT_MODIFIED, name) || starts(name, b"x-amz-server-side-encryption")
        }
    }
}

/// Whether `name` may be a header's name: a token.
pub(crate) fn token(name: &[u8]) -> bool {
    let token = |b: &u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b);
    !name.is_empty() && name.iter().all(token)
}

/// Whether `value` may be a header's value: no line break, no control
/// byte but a tab.
pub(crate) fn value(value: &[u8]) -> bool {
    value
        .iter()
        .all(|b| *b == b'\t' || (b' '..=b'~').contains(b) || *b >= 0x80)
}

/// Write `lines` at the start of `out`, `name: value\r\n` each: their
/// length. `None`, and what was written is not to be read, if one is
/// not a header or they do not fit.
pub(crate) fn put<'h, I>(out: &mut [u8], lines: I) -> Option<usize>
where
    I: IntoIterator<Item = (&'h [u8], &'h [u8])>,
{
    let mut at = 0;
    for (name, v) in lines {
        if !token(name) || !value(v) {
            return None;
        }
        let end = at + name.len() + 2 + v.len() + 2;
        let room = out.get_mut(at..end)?;
        let (n, rest) = room.split_at_mut(name.len());
        n.copy_from_slice(name);
        let (colon, rest) = rest.split_at_mut(2);
        colon.copy_from_slice(b": ");
        let (val, crlf) = rest.split_at_mut(v.len());
        val.copy_from_slice(v);
        crlf.copy_from_slice(b"\r\n");
        at = end;
    }
    Some(at)
}

/// The lines of `block`, written by [`put`]: each name and value.
pub(crate) fn lines(block: &[u8]) -> Lines<'_> {
    Lines(block)
}

/// The lines of a block of header lines, or of a head's fields once its
/// start line is taken off: `name: value`, the value without the blanks
/// around it.
pub(crate) struct Lines<'a>(&'a [u8]);

impl<'a> Iterator for Lines<'a> {
    type Item = (&'a [u8], &'a [u8]);

    fn next(&mut self) -> Option<(&'a [u8], &'a [u8])> {
        loop {
            if self.0.is_empty() {
                return None;
            }
            let end = self.0.iter().position(|b| *b == b'\n');
            let (line, rest) = match end {
                Some(at) => (&self.0[..at], &self.0[at + 1..]),
                None => (self.0, &[][..]),
            };
            self.0 = rest;
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            // The blank line that ends a head ends its fields.
            if line.is_empty() {
                self.0 = &[];
                return None;
            }
            if let Some(colon) = line.iter().position(|b| *b == b':') {
                return Some((&line[..colon], line[colon + 1..].trim_ascii()));
            }
        }
    }
}

/// The fields of a request head of `head` bytes: its lines after the
/// request line, up to the blank line.
pub(crate) fn fields(head: &[u8]) -> Lines<'_> {
    let start = head
        .iter()
        .position(|b| *b == b'\n')
        .map_or(head.len(), |at| at + 1);
    Lines(&head[start..])
}

#[cfg(test)]
#[path = "heads_tests.rs"]
mod tests;
