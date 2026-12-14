// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Appending to the disk tier's log, in the order that keeps it true.
//!
//! The log says a chunk holds a block only after the block's write has
//! ended well, and a chunk it named is written again only after the entry
//! that frees it has been appended. So a store that takes the log back
//! after this process has ended finds, in every chunk the log names, the
//! block the log names for it. Nothing is synced: what a process wrote,
//! the kernel holds when the process dies. After a reboot the log is not
//! taken back at all.
//!
//! Entries are written into one of two chunks while the other is being
//! appended: one record in flight, and each write one record. While a
//! new log takes the place of one that has grown, a record goes to both
//! of them for a time (`rewrite`), and is appended when both writes have
//! ended.

use super::format::{seal, RECORD_HEAD};
use super::logfile::Step;
use super::relog::{Doubt, Phase};
use super::tier::{DiskState, Job};
use super::{Placement, Store, StoreEvent};
use longshore_common::io::extents::Extents;
use longshore_common::io::Io;
use longshore_file::FileError;

impl<P: Placement> Store<P> {
    /// Write what the tier's chunks owe the log into the buffer being
    /// filled, as far as it has room, and append the buffer if none is
    /// being appended.
    pub(super) fn log_pump<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        self.log_fill(io);
        self.rewrite_swap(io);
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        // A tier that went off while it wrote its new log leaves it
        // unfinished, under its temporary name: the old one stays. And
        // nothing is appended to a log that failed, or is marked.
        let frozen = matches!(
            tier.state,
            DiskState::Off | DiskState::ReadOnly | DiskState::Stopped
        );
        if frozen || log.flying > 0 || !matches!(log.step, Step::Base | Step::Run) {
            return;
        }
        if log.fill == 0 {
            // Nothing more to say: a new log that holds all the tier
            // keeps takes the old one's place.
            if log.step == Step::Base {
                self.log_whole(io);
            }
            return self.rewrite_level(io, x);
        }
        let (Some(file), Some(buffer)) = (log.file, log.buffers[log.filling]) else {
            return;
        };
        let len = RECORD_HEAD + log.fill;
        seal(&mut io.buf(buffer.buf())[..len]);
        match tier
            .files
            .write_at(io, x, file, (buffer, 0, len as u32), log.off)
        {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Log;
                (log.flying, log.fill, log.out) = (len, 0, 1);
                log.filling = 1 - log.filling;
            }
            Err(why) => return self.log_old_failed(io, x, why),
        }
        self.rewrite_both(io, x, (buffer, len));
        self.rewrite_level(io, x);
    }

    /// An append to the log ended.
    ///
    /// Well: the chunks its record freed are free, once the record's
    /// other write, if it has one, has ended too. Not well: the log may
    /// end in half a record, and nothing may be appended behind that, so
    /// the tier takes no more blocks.
    pub(super) fn log_appended<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        result: Result<u64, FileError>,
    ) {
        let Some(log) = self.tier.as_mut().and_then(|tier| tier.log.as_mut()) else {
            return;
        };
        log.out = log.out.saturating_sub(1);
        if let Err(why) = result {
            self.log_old_failed(io, x, why);
        }
        self.log_part_done(io, x);
    }

    /// A record could not be appended to the log in use. It is the log
    /// that failed, unless a new one is being renamed over it, when
    /// nobody knows yet which is in place, or has been, when this one is
    /// nobody's.
    fn log_old_failed<IO: Io>(&mut self, io: &mut IO, x: &mut Extents, why: FileError) {
        let Some(log) = self.tier.as_mut().and_then(|tier| tier.log.as_mut()) else {
            return;
        };
        match log.re.phase {
            Phase::Rename => log.re.doubt = Doubt::Old(why),
            Phase::Swap => {}
            Phase::Idle
            | Phase::Open
            | Phase::Head
            | Phase::Base
            | Phase::Level
            | Phase::Both
            | Phase::DirOpen
            | Phase::DirSync
            | Phase::DirClose
            | Phase::Unmade
            | Phase::Drop => self.log_failed(io, x, why),
        }
    }

    /// A write of the record being appended ended: when none is left,
    /// and no write of it failed that is still to be judged, the record
    /// is appended, and the chunks it freed are free.
    pub(super) fn log_part_done<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        if log.out != 0 || log.flying == 0 || log.re.doubt != Doubt::None {
            return;
        }
        let len = core::mem::take(&mut log.flying);
        log.off += len as u64;
        self.counts.log_appends += 1;
        // The buffer that was appended is the one not being filled.
        tier.disk.appended(1 - log.filling);
        self.log_pump(io, x);
    }

    /// The log could not be appended to. A tier that runs takes no more
    /// blocks; one that was still writing what it keeps into a new log
    /// is off, and the old log, not yet renamed over, stays the true one.
    pub(super) fn log_failed<IO: Io>(&mut self, io: &mut IO, x: &mut Extents, why: FileError) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        if tier.state != DiskState::Ready {
            return tier.fail(io, why);
        }
        tier.state = DiskState::ReadOnly;
        let _: bool = tier.events.push(StoreEvent::DiskReadOnly { why });
        self.rewrite_give_up(io, x);
    }
}
