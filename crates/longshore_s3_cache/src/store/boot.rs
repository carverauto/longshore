// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The start of a disk tier that keeps a log: the old log taken back, the
//! cache files claimed if it is not, and a new log written that holds
//! what the tier keeps, before any chunk is written.
//!
//! The old log is taken back only if it was written in this boot, for a
//! tier of this shape, and names the run whose name each cache file
//! starts with. Otherwise, or if any of it does not check, the tier
//! starts cold, and this run writes its own name into each cache file
//! first, and syncs it: whatever log names those files from then on is
//! this run's or does not match them.
//!
//! A log that ends in the mark of a planned stop is taken back after a
//! reboot too: everything it names was synced. The start that takes it
//! back writes over the mark and syncs that before it writes a chunk, so
//! that no later start finds a mark that is no longer true.
//!
//! The new log is written under a temporary name and renamed over the old
//! one when it is whole, so that a process killed at any point here
//! leaves a log that is true: the old one, or the new. The directory it
//! lies in is synced then, before the tier is ready, so that the name
//! holds and the log it replaced is gone for good: starts that follow
//! one another leave no old logs behind on the disk.

use super::format::{record, seal, Entry, Header, Owner, Record, RECORD_HEAD};
use super::logfile::Step;
use super::tier::{DiskState, Job};
use super::{Placement, Store};
use longshore_common::io::extents::Extents;
use longshore_common::io::{Io, OpenFlags};
use longshore_file::{File, FileError};

impl<P: Placement> Store<P> {
    /// Every cache file is open and reserved: the tier is ready, or its
    /// old log is opened to be taken back.
    pub(super) fn files_ready<IO: Io>(&mut self, io: &mut IO) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return tier.ready();
        };
        // To read, and to write over a mark it may end in.
        let flags = OpenFlags::NONE.with_read(true).with_write(true);
        match tier.files.open(io, log.path(), flags) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = Step::OldOpen;
            }
            Err(why) => tier.fail(io, why),
        }
    }

    /// A step of the start ended: take the next.
    pub(super) fn booted<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        (file, result): (Option<File>, Result<u64, FileError>),
    ) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        // A step that ends after the tier went off is nobody's.
        if tier.state != DiskState::Opening {
            return;
        }
        let drives = tier.shape.drives;
        match (log.step, result) {
            (Step::OldOpen, Ok(_)) => {
                log.old = file;
                self.read_old(io, x, Step::OldHead);
            }
            // No log, or one that cannot be read: nothing to take back.
            (Step::OldOpen | Step::OldHead | Step::Owner(_) | Step::Replay, Err(_)) => {
                self.cold(io, x);
            }
            (Step::OldHead, Ok(n)) => self.head_read(io, x, n as usize),
            (Step::Owner(drive), Ok(_)) => self.owner_read(io, x, drive),
            (Step::Replay, Ok(n)) => {
                (log.got, log.at) = (n as usize, 0);
                self.replay_on(io, x);
            }
            (Step::Retract, Ok(_)) => self.sync_boot(io, None, Step::RetractSync),
            (Step::RetractSync, Ok(_)) => self.close_old(io, x),
            (Step::Claim(drive), Ok(_)) => self.sync_boot(io, Some(drive), Step::ClaimSync(drive)),
            (Step::ClaimSync(drive), Ok(_)) if drive + 1 < drives => {
                self.claim(io, x, drive + 1);
            }
            (Step::ClaimSync(_), Ok(_)) => self.close_old(io, x),
            (Step::OldClose, _) => self.open_new(io),
            (Step::NewOpen, Ok(_)) => {
                log.file = file;
                self.write_header(io, x);
            }
            (Step::NewHead, Ok(_)) => {
                (log.off, log.step) = (Header::LEN as u64, Step::Base);
                self.log_pump(io, x);
            }
            (Step::Rename, Ok(_)) => self.settle_new(io, Step::DirOpen),
            (Step::DirOpen, Ok(_)) => {
                log.dir = file;
                self.settle_new(io, Step::DirSync);
            }
            (Step::DirSync, Ok(_)) => self.settle_new(io, Step::DirClose),
            (Step::DirClose, _) => {
                log.step = Step::Run;
                tier.ready();
            }
            (
                Step::Retract
                | Step::RetractSync
                | Step::Claim(_)
                | Step::ClaimSync(_)
                | Step::NewOpen
                | Step::NewHead
                | Step::Rename
                | Step::DirOpen
                | Step::DirSync,
                Err(why),
            ) => {
                tier.fail(io, why);
            }
            (Step::Idle | Step::Base | Step::Run, _) => {}
        }
    }

    /// The first `n` bytes of the old log were read: go on if they are
    /// the header of a log of a tier of this shape.
    fn head_read<IO: Io>(&mut self, io: &mut IO, x: &mut Extents, n: usize) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let head = log.buffers[0].map(|b| Header::get(&io.buf(b.buf())[..n]));
        let Some(Some(header)) = head else {
            return self.cold(io, x);
        };
        if header.shape != tier.shape {
            return self.cold(io, x);
        }
        // A log of another boot is taken back only if it ends in the
        // mark of a planned stop: what it names was synced.
        log.foreign = header.boot != log.boot;
        (log.owner, log.got, log.at) = (header.owner, n, Header::LEN);
        self.read_owner(io, x, 0);
    }

    /// The start of the cache file of `drive` was read: go on if it is
    /// the file the old log names, to the next file and then to the
    /// log's records.
    fn owner_read<IO: Io>(&mut self, io: &mut IO, x: &mut Extents, drive: u32) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let shape = tier.shape;
        let wanted = Owner {
            shape,
            drive,
            owner: log.owner,
        };
        let found = log.buffers[1].map(|b| Owner::get(io.buf(b.buf())));
        if found != Some(Some(wanted)) {
            return self.cold(io, x);
        }
        if drive + 1 < shape.drives {
            self.read_owner(io, x, drive + 1);
        } else {
            self.replay_on(io, x);
        }
    }

    /// Read a block's worth of the old log, from where the bytes read so
    /// far are done with.
    fn read_old<IO: Io>(&mut self, io: &mut IO, x: &mut Extents, step: Step) {
        let block = self.cfg.block();
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let (Some(old), Some(buffer)) = (log.old, log.buffers[0]) else {
            return self.cold(io, x);
        };
        match tier.files.read_at(io, x, old, (buffer, 0, block), log.pos) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = step;
            }
            Err(_) => self.cold(io, x),
        }
    }

    /// Read the start of the cache file of `drive`: whose it is.
    fn read_owner<IO: Io>(&mut self, io: &mut IO, x: &mut Extents, drive: u32) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let file = tier.drive(drive);
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let (Some(file), Some(buffer)) = (file, log.buffers[1]) else {
            return self.cold(io, x);
        };
        let head = tier.shape.head;
        match tier.files.read_at(io, x, file, (buffer, 0, head), 0) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = Step::Owner(drive);
            }
            Err(_) => self.cold(io, x),
        }
    }

    /// Apply the records in the bytes read of the old log, and read on,
    /// until the log ends or a record of it does not check.
    fn replay_on<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let block = self.cfg.block() as usize;
        loop {
            let Some(log) = self.tier.as_mut().and_then(|tier| tier.log.as_mut()) else {
                return;
            };
            let Some(buffer) = log.buffers[0] else {
                return;
            };
            let (at, got) = (log.at, log.got);
            let read = record(&io.buf(buffer.buf())[at..got], block - RECORD_HEAD);
            match read {
                Record::Whole { entries, len } => {
                    // Where a mark is, should this be one.
                    log.mark_at = log.pos + at as u64;
                    if !self.replay(entries) {
                        return self.cold(io, x);
                    }
                    if let Some(old) = self.tier.as_mut().and_then(|tier| tier.log.as_mut()) {
                        old.at += len;
                    }
                }
                // The read reached the log's end: what is cut is the
                // last append of a process that was killed.
                Record::Cut if got < block => {
                    // A log of another boot must end in its mark, or in
                    // what a start of this boot wrote over it, and with
                    // nothing behind that.
                    if log.foreign && !((log.marked || log.retracted) && at == got) {
                        return self.cold(io, x);
                    }
                    let marked = log.marked;
                    // A deliberate bug the explorations must find: the
                    // mark is left to stand while chunks are written
                    // again.
                    #[cfg(longshore_mutant = "cache_mark_not_retracted")]
                    let marked = core::cmp::min(marked, false);
                    self.replayed();
                    return if marked {
                        self.retract(io, x)
                    } else {
                        self.close_old(io, x)
                    };
                }
                Record::Cut => {
                    log.pos += at as u64;
                    return self.read_old(io, x, Step::Replay);
                }
                Record::Bad => return self.cold(io, x),
            }
        }
    }

    /// The log that is taken back ends in the mark of a planned stop:
    /// write over the mark, and sync that, before anything else is
    /// written. From here chunks will be written again; a start after a
    /// crash must not find a mark that says they were not.
    fn retract<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let (Some(old), Some(buffer)) = (log.old, log.buffers[1]) else {
            return;
        };
        let over = Entry::Retracted { boot: log.boot };
        let len = RECORD_HEAD + over.len();
        let record = &mut io.buf(buffer.buf())[..len];
        over.put(&mut record[RECORD_HEAD..]);
        seal(record);
        match tier
            .files
            .write_at(io, x, old, (buffer, 0, len as u32), log.mark_at)
        {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = Step::Retract;
            }
            Err(why) => tier.fail(io, why),
        }
    }

    /// Sync the cache file of `drive`, or the old log, as step `step` of
    /// the start.
    fn sync_boot<IO: Io>(&mut self, io: &mut IO, drive: Option<u32>, step: Step) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let file = match drive {
            Some(drive) => tier.drive(drive),
            None => tier.log.as_ref().and_then(|log| log.old),
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        match file.map(|file| tier.files.sync(io, file, false)) {
            Some(Ok(ticket)) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = step;
            }
            Some(Err(why)) => tier.fail(io, why),
            None => tier.fail(io, FileError::Stale),
        }
    }

    /// The old log is not taken back: the store holds nothing, and this
    /// run claims the cache files, and syncs its claim, before it writes
    /// a chunk of them. Whatever log named them before, a mark at its end
    /// or not, names files that are no longer its own.
    fn cold<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        self.forget_all();
        if let Some(log) = self.tier.as_mut().and_then(|tier| tier.log.as_mut()) {
            log.owner = log.run;
        }
        self.claim(io, x, 0);
    }

    /// Write this run's name at the start of the cache file of `drive`.
    fn claim<IO: Io>(&mut self, io: &mut IO, x: &mut Extents, drive: u32) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let file = tier.drive(drive);
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let (Some(file), Some(buffer)) = (file, log.buffers[1]) else {
            return;
        };
        let shape = tier.shape;
        let page = &mut io.buf(buffer.buf())[..shape.head as usize];
        page.fill(0);
        Owner {
            shape,
            drive,
            owner: log.owner,
        }
        .put(page);
        match tier.files.write_at(io, x, file, (buffer, 0, shape.head), 0) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = Step::Claim(drive);
            }
            Err(why) => tier.fail(io, why),
        }
    }
}
