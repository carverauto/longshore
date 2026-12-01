// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The end of a rewrite of the log: every record written to both logs,
//! the rename, and the new log taken for the log; or the rewrite given
//! up, and the log that had grown left in use.
//!
//! While the rename is in flight nobody knows which log is in place. A
//! write to either that fails then is judged when the rename has ended:
//! it matters only if it failed on the log that is in place.

use super::relog::{Doubt, Phase};
use super::tier::Job;
use super::{Placement, Store};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::Io;
use longshore_file::FileError;

impl<P: Placement> Store<P> {
    /// The record whose append to the log in use has just begun goes to
    /// the new one too, if every record does: start that write.
    pub(super) fn rewrite_both<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        (buffer, len): (Extent, usize),
    ) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let Some(file) = log.re.file.filter(|_| log.re.both()) else {
            return;
        };
        let range = (buffer, 0, len as u32);
        match tier.files.write_at(io, x, file, range, log.re.off) {
            Ok(ticket) => {
                tier.jobs[ticket.index() as usize] = Job::Mirror;
                (log.re.off, log.re.ops) = (log.re.off + len as u64, log.re.ops + 1);
                (log.re.part, log.out) = (true, log.out + 1);
            }
            Err(why) => self.rewrite_part_failed(io, x, why),
        }
    }

    /// A record that goes to both logs could not be appended to the new
    /// one. Before the rename is begun the new log is given up; while it
    /// is in flight nobody knows yet whether that matters; and once the
    /// new log is in place it is the log that failed.
    fn rewrite_part_failed<IO: Io>(&mut self, io: &mut IO, x: &mut Extents, why: FileError) {
        let Some(log) = self.tier.as_mut().and_then(|tier| tier.log.as_mut()) else {
            return;
        };
        match log.re.phase {
            Phase::Rename => log.re.doubt = Doubt::New(why),
            Phase::Swap => self.log_failed(io, x, why),
            Phase::Idle
            | Phase::Open
            | Phase::Head
            | Phase::Base
            | Phase::Level
            | Phase::Both
            | Phase::Drop => self.rewrite_give_up(io, x),
        }
    }

    /// The append to the new log of the record that goes to both ended.
    pub(super) fn rewrite_mirrored<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        result: Result<u64, FileError>,
    ) {
        let Some(log) = self.tier.as_mut().and_then(|tier| tier.log.as_mut()) else {
            return;
        };
        log.re.ops = log.re.ops.saturating_sub(1);
        // Given up meanwhile: the record no longer waits for it.
        if !core::mem::take(&mut log.re.part) {
            return self.rewrite_pump(io, x);
        }
        log.out = log.out.saturating_sub(1);
        if let Err(why) = result {
            self.rewrite_part_failed(io, x, why);
        }
        self.log_part_done(io, x);
    }

    /// The rename of the new log over the old ended.
    pub(super) fn rewrite_renamed<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        result: Result<u64, FileError>,
    ) {
        let Some(log) = self.tier.as_mut().and_then(|tier| tier.log.as_mut()) else {
            return;
        };
        log.re.ops = log.re.ops.saturating_sub(1);
        let doubt = core::mem::replace(&mut log.re.doubt, Doubt::None);
        match (result, doubt) {
            // The new log is in place, and whole.
            (Ok(_), Doubt::None | Doubt::Old(_)) => log.re.phase = Phase::Swap,
            // In place, and a record of it is not.
            (Ok(_), Doubt::New(why)) => return self.log_failed(io, x, why),
            // The old log is in place, and whole.
            (Err(_), Doubt::None | Doubt::New(_)) => self.rewrite_give_up(io, x),
            (Err(_), Doubt::Old(why)) => return self.log_failed(io, x, why),
        }
        self.log_part_done(io, x);
    }

    /// When the new log is in place and no record is in flight to the
    /// old one: the new one is the log, and the old one is closed.
    pub(super) fn rewrite_swap<IO: Io>(&mut self, io: &mut IO) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        if log.re.phase != Phase::Swap || log.flying > 0 {
            return;
        }
        let old = core::mem::replace(&mut log.file, log.re.file.take());
        (log.off, log.seq) = (log.re.off, log.re.attempt);
        // The next when it has grown as much again, and past the bound.
        (log.re.phase, log.re.at) = (Phase::Idle, log.re.most.max(2 * log.off));
        tier.disk.unpass();
        if let Some(old) = old {
            tier.close(io, old);
        }
        self.counts.log_rewrites += 1;
    }

    /// A step of the rewrite failed, or the old log did: the old log
    /// stays the one in use, and the new file is closed when nothing is
    /// in flight on it.
    pub(super) fn rewrite_give_up<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        if matches!(log.re.phase, Phase::Idle | Phase::Drop) {
            return;
        }
        (log.re.phase, log.re.fill, log.re.flying) = (Phase::Drop, 0, 0);
        (log.re.half, log.re.tail) = (0, None);
        log.re.at = log.off + (log.re.most / 4).max(1);
        tier.disk.unpass();
        self.counts.log_rewrites_failed += 1;
        // A record on its way to both waits for the old log alone.
        if core::mem::take(&mut log.re.part) {
            log.out = log.out.saturating_sub(1);
            self.log_part_done(io, x);
        }
        self.rewrite_pump(io, x);
    }
}
