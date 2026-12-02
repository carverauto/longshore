// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The judge of what the origin answered: whether the bytes a fetch
//! received are the block it asked for, and whether an answer describes
//! an object.
//!
//! It decides from what the answer says and from what was asked, never
//! from what was hoped: a block is the block only when the origin
//! answered with a success for exactly the bytes asked, of the length
//! the block has, about the version the fetch named, and when its
//! checksum, where one came that covers the bytes, matches them. It
//! reads no byte of the body: the checksum is the origin's store's to
//! compare, a CRC-64/NVME, and nothing here is a cryptographic hash.

use longshore_s3::report::{Answer, End};
use longshore_s3::s3::Outcome as Ended;

/// What of an answer decides what it is taken for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Facts {
    pub(crate) status: u16,
    /// Its `Content-Range`: the first byte, the last, and the object's
    /// size where it says one.
    pub(crate) range: Option<(u64, u64, Option<u64>)>,
    /// Its `Content-Length`.
    pub(crate) length: Option<u64>,
    /// Bytes of body received.
    pub(crate) body: u32,
    /// Whether they match the answer's checksum; `None` for an answer
    /// with none that covers them.
    pub(crate) verified: Option<bool>,
    /// A header was there and could not be read.
    pub(crate) malformed: bool,
    /// Whether its ETag is the one the fetch named; `None` for an answer
    /// without one, or a fetch that named none.
    pub(crate) same: Option<bool>,
}

/// The block a fetch asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Asked {
    /// Its first byte in the object, and how many it has: at least one.
    pub(crate) first: u64,
    pub(crate) len: u32,
    /// The object's size.
    pub(crate) size: u64,
    /// The block is the whole object, and was asked for without a range.
    pub(crate) whole: bool,
}

/// What an answer to the fetch of a block is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Verdict {
    /// The block.
    Block,
    /// The object is not the version asked for.
    Changed,
    /// No object is there.
    Gone,
    /// This status, which is no success.
    Refused(u16),
    /// A success that is not the block.
    Wrong,
}

/// What an answer to the first sight of a path is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sight {
    /// An object of this many bytes.
    Object(u64),
    Gone,
    Refused(u16),
    /// A success that describes no object.
    Wrong,
}

/// What an answer to a question whether a path is still at a version
/// is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Confirm {
    /// The version is current: the origin said it was not modified.
    Unchanged,
    /// An object of this many bytes, which is the version asked about if
    /// its ETag, still to be read from the answer, is the one named.
    Object(u64),
    Gone,
    Refused(u16),
    /// A success, or a "not modified" of another ETag, that says nothing
    /// of the version.
    Wrong,
}

/// The answer of a fetch that ended with `ended`, if the origin gave
/// one.
pub(crate) fn answered(ended: &Ended) -> Option<Answer> {
    let Ended::Report(report) = *ended else {
        return None;
    };
    match report.end() {
        End::Answered(answer) => Some(answer),
        End::NotSent(_) | End::Unknown(_) => None,
    }
}

/// What `answer` says, to a fetch that named the version of ETag
/// `named`, if it named one.
pub(crate) fn facts(answer: &Answer, named: Option<&[u8]>) -> Facts {
    let same = match (answer.etag(), named) {
        (Some(got), Some(named)) => Some(got.as_bytes() == named),
        (None, _) | (_, None) => None,
    };
    Facts {
        status: answer.status(),
        range: answer
            .content_range()
            .map(|range| (range.first(), range.last(), range.size())),
        length: answer.content_length(),
        body: answer.body_len(),
        verified: answer.verified(),
        malformed: answer.malformed(),
        same,
    }
}

/// What the answer `got` is to the fetch of block `asked`.
pub(crate) fn block(got: &Facts, asked: &Asked) -> Verdict {
    let ranged = match got.status {
        200 => false,
        206 => true,
        404 => return Verdict::Gone,
        412 => return Verdict::Changed,
        other if (200..300).contains(&other) => return Verdict::Wrong,
        other => return Verdict::Refused(other),
    };
    // Bytes of another version are never the block, whatever else the
    // answer says: an origin that does not heed the precondition is
    // caught here.
    if got.same == Some(false) {
        return Verdict::Changed;
    }
    let last = asked.first + u64::from(asked.len) - 1;
    let exact = |(first, to, size): (u64, u64, Option<u64>)| {
        first == asked.first && to == last && size.is_none_or(|size| size == asked.size)
    };
    // The whole object was asked for without a range, and is answered
    // without one; a range is answered with that range.
    let ranges = if asked.whole {
        !ranged
    } else {
        ranged && got.range.is_some_and(exact)
    };
    let long = got.body == asked.len && got.length.is_none_or(|n| n == u64::from(asked.len));
    if ranges && long && got.verified != Some(false) && !got.malformed {
        Verdict::Block
    } else {
        Verdict::Wrong
    }
}

/// What the answer `got` is to the first sight of a path. An object it
/// describes has an ETag still to be read from the answer.
pub(crate) fn sight(got: &Facts) -> Sight {
    match (got.status, got.length) {
        (200, Some(size)) if !got.malformed => Sight::Object(size),
        (404, _) => Sight::Gone,
        (other, _) if (200..300).contains(&other) => Sight::Wrong,
        (other, _) => Sight::Refused(other),
    }
}

/// What the answer `got` is to a question whether a path is still at
/// the version whose ETag was named.
pub(crate) fn confirm(got: &Facts) -> Confirm {
    match (got.status, sight(got)) {
        (304, _) if got.same != Some(false) && !got.malformed => Confirm::Unchanged,
        (304, _) | (_, Sight::Wrong) => Confirm::Wrong,
        (_, Sight::Object(size)) => Confirm::Object(size),
        (_, Sight::Gone) => Confirm::Gone,
        (_, Sight::Refused(status)) => Confirm::Refused(status),
    }
}

#[cfg(test)]
#[path = "judge_tests.rs"]
mod tests;
