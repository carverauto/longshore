// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! How far a rewrite of the log has come, and the new log it writes:
//! the state `rewrite` and `handover` work on.

use super::format::RECORD_HEAD;
use longshore_common::io::extents::Extent;
use longshore_file::{File, FileError};

/// How far a rewrite of the log has come.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Phase {
    /// None is under way.
    Idle,
    /// The new log is being made, under its temporary name.
    Open,
    /// Its header is being written.
    Head,
    /// What the tier keeps is being written into it, chunk by chunk.
    Base,
    /// Every chunk was passed: the chunks the old log still names and
    /// the new one never did are waited for.
    Level,
    /// Every record goes to both logs.
    Both,
    /// And the new one is being renamed over the old.
    Rename,
    /// It is in place: when nothing is in flight to the old log, the new
    /// one is the log.
    Swap,
    /// The new log is the log: the directory it lies in is being opened,
    /// synced and closed, so that its name holds and the old log is gone
    /// for good.
    DirOpen,
    DirSync,
    DirClose,
    /// Given up while the new file was being made: when it is made, it
    /// is closed.
    Unmade,
    /// Given up: the new file is being closed, behind whatever was in
    /// flight on it.
    Drop,
}

/// A write that failed while the rename was in flight: to the old log,
/// or to the new.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Doubt {
    None,
    Old(FileError),
    New(FileError),
}

/// The log being written to take the place of the one in use.
pub(crate) struct Relog {
    pub(crate) phase: Phase,
    pub(crate) file: Option<File>,
    /// A chunk of the memory tier's class, the store's own: the new
    /// log's base is written from it. It is used as two halves, one
    /// filled with entries while a record is appended from the other.
    pub(crate) buffer: Option<Extent>,
    /// The half being filled, the bytes of entries in it, and the bytes
    /// of the record being appended from the other; 0 when none is.
    pub(crate) half: usize,
    pub(crate) fill: usize,
    pub(crate) flying: usize,
    /// Where the next record goes in the new log; and, once every
    /// record goes to both logs, where the last of its own goes, which
    /// was in its chunk then and is not appended yet.
    pub(crate) off: u64,
    pub(crate) tail: Option<u64>,
    /// The record being appended to the old log is being appended to
    /// the new one too, and that has not ended.
    pub(crate) part: bool,
    pub(crate) doubt: Doubt,
    /// The number of this rewrite, or of the last: a path is named in
    /// the new log when it carries it.
    pub(crate) attempt: u32,
    /// The length of the log at which the next rewrite begins, and the
    /// bound it is planned with; 0 for a log that is never rewritten.
    pub(crate) at: u64,
    pub(crate) most: u64,
    /// Chunks its cursor says in one poll what they keep, at most.
    pub(crate) scan: u32,
}

impl Relog {
    pub(crate) const fn new(most: u64, scan: u32) -> Relog {
        Relog {
            phase: Phase::Idle,
            file: None,
            buffer: None,
            half: 0,
            fill: 0,
            flying: 0,
            off: 0,
            tail: None,
            part: false,
            doubt: Doubt::None,
            attempt: 1,
            at: most,
            most,
            scan,
        }
    }

    /// Whether what the old log is told of a chunk the cursor has passed
    /// is told to the new one too, into its own chunk.
    pub(crate) const fn mirrors(&self) -> bool {
        matches!(self.phase, Phase::Base | Phase::Level)
    }

    /// Whether every record goes to both logs.
    pub(crate) const fn both(&self) -> bool {
        matches!(self.phase, Phase::Both | Phase::Rename | Phase::Swap)
    }

    /// Room for entries in the half of the new log's own chunk that is
    /// being filled, of a chunk of `block` bytes.
    pub(crate) const fn room(&self, block: usize) -> usize {
        block / 2 - RECORD_HEAD - self.fill
    }

    /// Where in that chunk the next entry goes.
    pub(crate) const fn at(&self, block: usize) -> usize {
        self.half * (block / 2) + RECORD_HEAD + self.fill
    }
}

#[cfg(test)]
#[path = "relog_tests.rs"]
mod tests;
