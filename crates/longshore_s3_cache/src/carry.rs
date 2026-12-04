// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The headers of a client's write that go on to the origin with it:
//! every one but those of the hop to the cache and of its signature,
//! which the cache's own request to the origin sets (`heads::relayed`,
//! and what the origin's store sets itself: `options::is_reserved`).
//! Its content headers, user metadata, tagging, storage class, access
//! control, encryption, object lock, conditions and checksums among
//! them, as sent, in the order sent. A header sent on several lines goes
//! as one, its values joined by `", "`, which means the same.
//!
//! What cannot be carried whole is refused before anything is sent: a
//! value that is not text, or more than an `Options` holds (more than a
//! store takes in a request head).

use crate::heads;
use crate::refusal::Refusal;
use longshore_s3::options::{is_forwarded, is_reserved, Options, OPTIONS_BYTES};

/// The headers of the client's request of `head` that go on with a call
/// the cache makes of it itself.
pub(crate) fn options_of(head: &[u8]) -> Result<Options, Refusal> {
    carried(head, Carry::Own, Options::new())
}

/// The headers of the client's request of `head` that go on with it sent
/// on whole ([`S3::forward`](longshore_s3::s3::S3::forward)): also its
/// `Range` and `x-amz-copy-source`.
pub(crate) fn forwarded_of(head: &[u8]) -> Result<Options, Refusal> {
    carried(head, Carry::Whole, Options::new())
}

/// The headers of the client's read of `head` that go with each fetch of
/// a block of it relayed without caching: all but its range and its
/// conditions, the block being asked for by `range`, at `etag` if one is
/// named (a `GetPart` names none: S3 refuses conditions on it).
pub(crate) fn block_of(head: &[u8], range: &str, etag: Option<&str>) -> Result<Options, Refusal> {
    let options = Options::new().forwarded("range", range);
    let options = match etag {
        Some(etag) => options.and_then(|o| o.header("if-match", etag)),
        None => options,
    };
    carried(head, Carry::Block, options.ok_or(Refusal::Bad)?)
}

/// The headers of the client's `GetPart` of `head` that go with the
/// fetch of `range` that stands for its HEAD: all but its own range, its
/// conditions among them, so that the origin weighs them.
pub(crate) fn probe_of(head: &[u8], range: &str) -> Result<Options, Refusal> {
    let options = Options::new().forwarded("range", range);
    carried(head, Carry::Own, options.ok_or(Refusal::Bad)?)
}

/// Which of a client's headers go on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Carry {
    /// With a call the origin's store names itself: none it sets.
    Own,
    /// With a request sent on whole: those it names too.
    Whole,
    /// With the fetch of a block of a read: not its range, nor its
    /// conditions, nor a request for checksums a range has none of.
    Block,
}

/// What of a block's fetch the cache names itself.
const BLOCK_OWN: [&str; 6] = [
    "range",
    "if-match",
    "if-none-match",
    "if-modified-since",
    "if-unmodified-since",
    "x-amz-checksum-mode",
];

fn carried(head: &[u8], carry: Carry, mut options: Options) -> Result<Options, Refusal> {
    let mut joined = [0u8; OPTIONS_BYTES];
    for (k, (name, _)) in heads::fields(head).enumerate() {
        let text = core::str::from_utf8(name).map_err(|_| Refusal::Bad)?;
        let reserved = is_reserved(text) && !(carry == Carry::Whole && is_forwarded(text));
        let own = carry == Carry::Block && BLOCK_OWN.iter().any(|n| n.eq_ignore_ascii_case(text));
        if !heads::relayed(name) || reserved || own {
            continue;
        }
        let same = |(other, _): &(&[u8], &[u8])| other.eq_ignore_ascii_case(name);
        if heads::fields(head).take(k).any(|line| same(&line)) {
            continue;
        }
        let mut len = 0;
        for (_, value) in heads::fields(head).filter(same) {
            let sep: &[u8] = if len == 0 { b"" } else { b", " };
            let end = len + sep.len() + value.len();
            let room = joined.get_mut(len..end).ok_or(Refusal::Bad)?;
            room[..sep.len()].copy_from_slice(sep);
            room[sep.len()..].copy_from_slice(value);
            len = end;
        }
        let value = core::str::from_utf8(&joined[..len]).map_err(|_| Refusal::Bad)?;
        options = options.forwarded(text, value).ok_or(Refusal::Bad)?;
    }
    Ok(options)
}

#[cfg(test)]
#[path = "carry_tests.rs"]
mod tests;
