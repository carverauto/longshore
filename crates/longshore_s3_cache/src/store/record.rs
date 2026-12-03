// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The records of a log: each a length, a CRC-32C and that many bytes of
//! entries, so that a log cut anywhere by a kill is read up to its last
//! whole record and no further.

use super::format::Reader;

/// Bytes of a record before its entries: their length, and their CRC-32C.
pub(crate) const RECORD_HEAD: usize = 8;

/// Make `record` a record: its first [`RECORD_HEAD`] bytes say how many
/// bytes of entries follow them, and what their CRC-32C is.
pub(crate) fn seal(record: &mut [u8]) {
    let (head, entries) = record.split_at_mut(RECORD_HEAD);
    head[..4].copy_from_slice(&(entries.len() as u32).to_le_bytes());
    head[4..].copy_from_slice(&longshore_crc::crc32c(entries).to_le_bytes());
}

/// What the bytes of a log hold at some place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Record<'a> {
    /// A record that checks: its entries, and the bytes it takes, head
    /// and all.
    Whole { entries: &'a [u8], len: usize },
    /// A record that goes on past the bytes given: more must be read, or
    /// the log ends here, cut by a kill.
    Cut,
    /// Not a record: a length no record has, or entries that do not
    /// check.
    Bad,
}

/// The record `bytes` start with. No record has no entry, or more than
/// `most` bytes of them.
pub(crate) fn record(bytes: &[u8], most: usize) -> Record<'_> {
    let mut r = Reader(bytes);
    let (Some(len), Some(crc)) = (r.u32(), r.u32()) else {
        return Record::Cut;
    };
    let len = len as usize;
    if len == 0 || len > most {
        return Record::Bad;
    }
    let Some(entries) = r.bytes(len) else {
        return Record::Cut;
    };
    if longshore_crc::crc32c(entries) != crc {
        return Record::Bad;
    }
    Record::Whole {
        entries,
        len: RECORD_HEAD + len,
    }
}
