// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The query of a request S3 serves on the object itself, `/key?params`,
//! read once when the request head arrives. A query with any other
//! parameter leaves the whole target to name what is stored, as the
//! parts of a multipart upload are.

use super::consts::LIST_TARGET_MAX;
use super::percent_decode;

/// The `response-*` parameters and the header each one sets on a read.
pub(super) const OVERRIDES: [(&[u8], &str); 6] = [
    (b"response-content-type", "Content-Type"),
    (b"response-content-language", "Content-Language"),
    (b"response-expires", "Expires"),
    (b"response-cache-control", "Cache-Control"),
    (b"response-content-disposition", "Content-Disposition"),
    (b"response-content-encoding", "Content-Encoding"),
];

/// Where each override's decoded value lies in a buffer, if it was asked for.
pub(super) type Overrides = [Option<(usize, usize)>; OVERRIDES.len()];

/// The `partNumber` a read asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Part {
    /// None was asked for.
    Whole,
    /// This part.
    Number(u32),
    /// A value that is not a number.
    Bad,
}

/// What an object query asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ObjectQuery {
    /// Bytes of the query, kept in the connection's target after the
    /// path and its `?`.
    pub(super) len: usize,
    /// The `versionId`, zero for none; one this server never gave out is
    /// `u32::MAX`, which matches nothing.
    pub(super) version: u32,
    pub(super) part: Part,
    /// `tagging`: the request is about the object's tags.
    pub(super) tagging: bool,
    /// `retention`: the request is about the object's Object Lock retention.
    pub(super) retention: bool,
    /// `legal-hold`: the request is about the object's Object Lock legal hold.
    pub(super) legal_hold: bool,
    /// Conflicting subresources were sent in the same query.
    pub(super) conflicting: bool,
    /// At least one `response-*` parameter was given.
    pub(super) overrides: bool,
    /// A value is not one a response could carry.
    pub(super) bad: bool,
}

impl ObjectQuery {
    /// No query.
    pub(super) const NONE: ObjectQuery = ObjectQuery {
        len: 0,
        version: 0,
        part: Part::Whole,
        tagging: false,
        retention: false,
        legal_hold: false,
        conflicting: false,
        overrides: false,
        bad: false,
    };

    /// Whether a subresource names what the request is about: the
    /// object's tags, its retention or its legal hold.
    pub(super) const fn about_object(&self) -> bool {
        self.tagging || self.retention || self.legal_hold
    }

    /// Read `query`, the bytes after a `?`, of a `method` request on an
    /// object. `None` if a parameter is not one S3 serves on the object
    /// for that method.
    pub(super) fn read(method: &[u8], query: &[u8]) -> Option<ObjectQuery> {
        let read_like = matches!(method, b"GET" | b"HEAD");
        let tags_like = matches!(method, b"GET" | b"PUT" | b"DELETE");
        let lock_like = matches!(method, b"GET" | b"PUT");
        if !read_like && !tags_like {
            return None;
        }
        let mut q = ObjectQuery {
            len: query.len(),
            ..ObjectQuery::NONE
        };
        let mut value = [0u8; LIST_TARGET_MAX];
        for pair in query.split(|b| *b == b'&').filter(|p| !p.is_empty()) {
            let (name, raw) = match pair.iter().position(|b| *b == b'=') {
                Some(at) => (&pair[..at], &pair[at + 1..]),
                None => (pair, &b""[..]),
            };
            let decoded = percent_decode(raw, &mut value);
            let v = &value[..decoded];
            match name {
                b"versionId" => q.version = version(v),
                b"x-id" => {}
                b"tagging" if tags_like => q.tagging = true,
                b"retention" if lock_like => q.retention = true,
                b"legal-hold" if lock_like => q.legal_hold = true,
                b"partNumber" if read_like => {
                    q.part = core::str::from_utf8(v)
                        .ok()
                        .and_then(|n| n.parse().ok())
                        .map_or(Part::Bad, Part::Number);
                }
                _ if read_like && OVERRIDES.iter().any(|(n, _)| *n == name) => {
                    q.overrides = true;
                    q.bad |= v.iter().any(|b| *b < 0x20 && *b != b'\t' || *b == 0x7f);
                }
                _ => return None,
            }
        }
        let has_lock = q.retention || q.legal_hold;
        let subresources = u8::from(q.tagging)
            + u8::from(q.retention)
            + u8::from(q.legal_hold)
            + u8::from(q.part != Part::Whole);
        q.conflicting = has_lock && subresources > 1;
        Some(q)
    }
}

/// The version a `versionId` value names: `sim-v<n>` is version `n`.
fn version(v: &[u8]) -> u32 {
    core::str::from_utf8(v)
        .ok()
        .and_then(|v| v.strip_prefix("sim-v")?.parse().ok())
        .unwrap_or(u32::MAX)
}

/// Decode the `response-*` values of `query` into `out`. The last of a
/// repeated parameter counts.
pub(super) fn overrides(query: &[u8], out: &mut [u8]) -> Overrides {
    let mut found: Overrides = [None; OVERRIDES.len()];
    let mut n = 0;
    for pair in query.split(|b| *b == b'&') {
        let Some(at) = pair.iter().position(|b| *b == b'=') else {
            continue;
        };
        let Some(which) = OVERRIDES.iter().position(|(name, _)| *name == &pair[..at]) else {
            continue;
        };
        let len = percent_decode(&pair[at + 1..], &mut out[n..]);
        found[which] = Some((n, len));
        n += len;
    }
    found
}
