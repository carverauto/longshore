// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A disk tier's files as a program names them, and the state of its
//! log: which file it appends to, where, from which chunk, and how far a
//! start has come in taking the old log back.

use super::format::Id;
use super::relog::Relog;
use longshore_common::io::extents::Extent;
use longshore_file::File;

/// The files of a disk tier: its cache files, one a drive, and its log
/// if it keeps one.
#[derive(Clone, Copy, Debug)]
pub struct DiskFiles<'a> {
    pub(crate) drives: &'a [&'a str],
    pub(crate) log: Option<(&'a str, Id, Id)>,
}

impl<'a> DiskFiles<'a> {
    /// The cache files at `drives`, each made if it is not there.
    #[must_use]
    pub const fn new(drives: &'a [&'a str]) -> DiskFiles<'a> {
        DiskFiles { drives, log: None }
    }

    /// The log at `path`, for a store planned with one.
    ///
    /// `boot` says which boot of the machine this is: a log written in
    /// another is not taken back, since nothing of the tier was ever
    /// synced. `run` tells this start of the program from every other:
    /// 16 random bytes. A start that does not take the log back writes
    /// its `run` into each cache file before it writes a chunk, so that
    /// a log of other files, or of these files as another start left
    /// them, is never taken for theirs.
    #[must_use]
    pub const fn with_log(mut self, path: &'a str, boot: [u8; 16], run: [u8; 16]) -> DiskFiles<'a> {
        self.log = Some((path, boot, run));
        self
    }
}

/// How far a tier that keeps a log has come in taking the old one back
/// and starting its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Step {
    /// The cache files are not open yet.
    Idle,
    /// The old log is being opened.
    OldOpen,
    /// Its first bytes are being read.
    OldHead,
    /// The start of the cache file of this drive is being read.
    Owner(u32),
    /// More of the old log's records are being read.
    Replay,
    /// What was a mark in the old log is being written over, and then
    /// synced.
    Retract,
    RetractSync,
    /// This start's name is being written into the cache file of this
    /// drive, and then synced.
    Claim(u32),
    ClaimSync(u32),
    /// The old log is being closed.
    OldClose,
    /// The new log is being made, under its temporary name.
    NewOpen,
    /// Its header is being written.
    NewHead,
    /// What the tier keeps is being written into it.
    Base,
    /// It is being renamed over the old one.
    Rename,
    /// The directory it lies in is being opened, synced and closed, so
    /// that its name holds and the log it replaced is gone for good.
    DirOpen,
    DirSync,
    DirClose,
    /// The tier runs, and appends as it goes.
    Run,
}

/// How far a planned stop has come.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Stop {
    /// None was asked for.
    No,
    /// Blocks in memory are being written to disk, in the policy's order.
    Saving,
    /// No more are started: what is in flight ends, and the log says it.
    Draining,
    /// The cache file of this drive is being synced.
    File(u32),
    /// The log is being synced.
    LogSync,
    /// The directory of this file, the drives' and then the log's, is
    /// being opened, synced or closed.
    DirOpen(u32),
    DirSync(u32),
    DirClose(u32),
    /// The mark is being appended to the log.
    Mark,
    /// The log is being synced with its mark.
    MarkSync,
    /// The stop has ended: nothing more is written.
    Done,
    /// A sync or the mark failed: the stop ended with no mark.
    Failed,
}

/// What a temporary log's name ends with.
const NEW: &[u8] = b".new";

/// A disk tier's log: the file it appends to, and the old one while it
/// is taken back.
pub(crate) struct Log {
    pub(crate) step: Step,
    /// The log appended to.
    pub(crate) file: Option<File>,
    /// The log of the run before.
    pub(crate) old: Option<File>,
    /// Where the next record goes.
    pub(crate) off: u64,
    /// Two chunks of the memory tier's class, the store's own: one is
    /// filled with entries while the other is appended.
    pub(crate) buffers: [Option<Extent>; 2],
    pub(crate) filling: usize,
    /// Bytes of entries in the buffer being filled.
    pub(crate) fill: usize,
    /// Bytes of the record being appended; 0 when none is.
    pub(crate) flying: usize,
    pub(crate) boot: Id,
    pub(crate) run: Id,
    /// The run that claimed the cache files.
    pub(crate) owner: Id,
    /// Where in the old log the bytes read start, how many were read,
    /// and how many of those are done with.
    pub(crate) pos: u64,
    pub(crate) got: usize,
    pub(crate) at: usize,
    /// The log's path, and behind it what a temporary log's name ends
    /// with.
    pub(super) names: Box<[u8]>,
    pub(super) name_len: usize,
    /// Whether the log taken back ended in the mark of a planned stop,
    /// and where in the log the record of the mark starts.
    pub(crate) marked: bool,
    pub(crate) mark_at: u64,
    /// The log taken back ends where a start of this boot wrote over
    /// such a mark: no chunk has been written since.
    pub(crate) retracted: bool,
    /// The old log was written in another boot: it is taken back only
    /// if it ends in a mark.
    pub(crate) foreign: bool,
    pub(crate) stop: Stop,
    /// A planned stop has begun, and the log is not told yet.
    pub(crate) owes_saving: bool,
    /// Blocks a planned stop has sent to disk so far.
    pub(crate) rank: u32,
    /// The directory a planned stop has open to sync.
    pub(crate) dir: Option<File>,
    /// The directory of each cache file, and last the log's: room for a
    /// path each, and how long each is.
    pub(super) dirs: Box<[u8]>,
    pub(super) dir_lens: Box<[u16]>,
    /// Writes of the record being appended that have not ended: one, or
    /// two while a new log is written the same records.
    pub(crate) out: u8,
    /// The number of the log in use: a path is named in it when it
    /// carries this number or a later one.
    pub(crate) seq: u32,
    /// The log being written to take this one's place, if one is.
    pub(crate) re: Relog,
}

impl Log {
    /// A log not yet named, for a tier of `drives` cache files, whose
    /// files take paths of up to `path_max` bytes.
    /// Past `most` bytes it is rewritten, 0 for never, by a cursor that
    /// looks at `scan` chunks a poll.
    pub(crate) fn new(path_max: u32, drives: u32, (most, scan): (u64, u32)) -> Log {
        Log {
            step: Step::Idle,
            file: None,
            old: None,
            off: 0,
            buffers: [None; 2],
            filling: 0,
            fill: 0,
            flying: 0,
            boot: [0; 16],
            run: [0; 16],
            owner: [0; 16],
            pos: 0,
            got: 0,
            at: 0,
            names: vec![0; path_max as usize].into_boxed_slice(),
            name_len: 0,
            marked: false,
            retracted: false,
            mark_at: 0,
            foreign: false,
            stop: Stop::No,
            owes_saving: false,
            rank: 0,
            dir: None,
            dirs: vec![0; (drives as usize + 1) * path_max as usize].into_boxed_slice(),
            dir_lens: vec![0; drives as usize + 1].into_boxed_slice(),
            out: 0,
            seq: 1,
            re: Relog::new(most, scan),
        }
    }

    /// The log's path.
    pub(crate) fn path(&self) -> &str {
        core::str::from_utf8(&self.names[..self.name_len]).unwrap_or_default()
    }

    /// The path a new log has until it is whole.
    pub(crate) fn new_path(&self) -> &str {
        core::str::from_utf8(&self.names[..self.name_len + NEW.len()]).unwrap_or_default()
    }

    /// The directory of file `i`: the cache files', and last the log's.
    pub(crate) fn dir_path(&self, i: u32) -> &str {
        let room = self.names.len();
        let at = i as usize * room;
        let len = usize::from(self.dir_lens.get(i as usize).copied().unwrap_or(0));
        let dir = self.dirs.get(at..at + len).unwrap_or_default();
        core::str::from_utf8(dir).unwrap_or_default()
    }

    /// Remember the directory `path`, a file's, lies in as that of file
    /// `i`: what a planned stop syncs so that the file's name outlasts a
    /// reboot.
    pub(crate) fn dir_of(&mut self, i: usize, path: &str) {
        let dir = match path.rfind('/') {
            Some(0) => "/",
            Some(slash) => &path[..slash],
            None => ".",
        };
        // A path longer than the files take is refused when it is opened.
        let (at, room) = (i * self.names.len(), self.names.len());
        if dir.len() <= room {
            self.dirs[at..at + dir.len()].copy_from_slice(dir.as_bytes());
            self.dir_lens[i] = dir.len() as u16;
        }
    }

    /// Remember `path`. `false` if it, with what a temporary name ends
    /// with, is longer than the files take.
    pub(crate) fn name(&mut self, path: &str) -> bool {
        let len = path.len();
        if path.is_empty() || len + NEW.len() > self.names.len() {
            return false;
        }
        self.names[..len].copy_from_slice(path.as_bytes());
        self.names[len..len + NEW.len()].copy_from_slice(NEW);
        self.name_len = len;
        true
    }
}

#[cfg(test)]
#[path = "logfile_tests.rs"]
mod tests;
