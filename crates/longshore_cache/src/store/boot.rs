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
//! first: whatever log names those files from then on is this run's or
//! does not match them.
//!
//! The new log is written under a temporary name and renamed over the old
//! one when it is whole, so that a process killed at any point here
//! leaves a log that is true: the old one, or the new.

use super::format::{record, Header, Owner, Record, RECORD_HEAD};
use super::logfile::Step;
use super::tier::Job;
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
        let flags = OpenFlags::NONE.with_read(true);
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
        let shape = tier.shape;
        match (log.step, result) {
            (Step::OldOpen, Ok(_)) => {
                log.old = file;
                self.read_old(io, x, Step::OldHead);
            }
            // No log, or one that cannot be read: nothing to take back.
            (Step::OldOpen | Step::OldHead | Step::Owner(_) | Step::Replay, Err(_)) => {
                self.cold(io, x);
            }
            (Step::OldHead, Ok(n)) => {
                let head = log.buffers[0].map(|b| Header::get(&io.buf(b.buf())[..n as usize]));
                let Some(Some(header)) = head else {
                    return self.cold(io, x);
                };
                if header.shape != shape || header.boot != log.boot {
                    return self.cold(io, x);
                }
                (log.owner, log.got, log.at) = (header.owner, n as usize, Header::LEN);
                self.read_owner(io, x, 0);
            }
            (Step::Owner(drive), Ok(_)) => {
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
            (Step::Replay, Ok(n)) => {
                (log.got, log.at) = (n as usize, 0);
                self.replay_on(io, x);
            }
            (Step::Claim(drive), Ok(_)) if drive + 1 < shape.drives => {
                self.claim(io, x, drive + 1);
            }
            (Step::Claim(_), Ok(_)) => self.close_old(io, x),
            (Step::OldClose, _) => self.open_new(io),
            (Step::NewOpen, Ok(_)) => {
                log.file = file;
                self.write_header(io, x);
            }
            (Step::NewHead, Ok(_)) => {
                (log.off, log.step) = (Header::LEN as u64, Step::Base);
                self.log_pump(io, x);
            }
            (Step::Rename, Ok(_)) => {
                log.step = Step::Run;
                tier.ready();
            }
            (Step::Claim(_) | Step::NewOpen | Step::NewHead | Step::Rename, Err(why)) => {
                tier.fail(io, why);
            }
            (Step::Idle | Step::Base | Step::Run, _) => {}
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
                    self.replayed();
                    return self.close_old(io, x);
                }
                Record::Cut => {
                    log.pos += at as u64;
                    return self.read_old(io, x, Step::Replay);
                }
                Record::Bad => return self.cold(io, x),
            }
        }
    }

    /// The old log is not taken back: the store holds nothing, and this
    /// run claims the cache files before it writes a chunk of them.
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

    /// Close the old log, if one was opened, and go on to the new.
    fn close_old<IO: Io>(&mut self, io: &mut IO, _x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let closing = log.old.take().map(|old| tier.files.close(io, old));
        match closing {
            Some(Ok(ticket)) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = Step::OldClose;
            }
            Some(Err(_)) | None => self.open_new(io),
        }
    }

    /// Make the new log, empty, under its temporary name.
    fn open_new<IO: Io>(&mut self, io: &mut IO) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let flags = OpenFlags::NONE
            .with_write(true)
            .with_create(true)
            .with_empty(true);
        match tier.files.open(io, log.new_path(), flags) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = Step::NewOpen;
            }
            Err(why) => tier.fail(io, why),
        }
    }

    /// Write the new log's header: this boot, this tier's shape, and the
    /// run that claimed the cache files.
    fn write_header<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let (Some(file), Some(buffer)) = (log.file, log.buffers[0]) else {
            return;
        };
        Header {
            shape: tier.shape,
            boot: log.boot,
            owner: log.owner,
        }
        .put(io.buf(buffer.buf()));
        let len = Header::LEN as u32;
        match tier.files.write_at(io, x, file, (buffer, 0, len), 0) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = Step::NewHead;
            }
            Err(why) => tier.fail(io, why),
        }
    }

    /// The new log holds all the tier keeps: it takes the old one's
    /// name.
    pub(super) fn log_whole<IO: Io>(&mut self, io: &mut IO) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        match tier.files.rename(io, log.new_path(), log.path()) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = Step::Rename;
            }
            Err(why) => tier.fail(io, why),
        }
    }
}
