// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The new log of a start: made under a temporary name, given its
//! header, and renamed over the old one when it holds all the tier keeps;
//! then the directory it lies in is synced. What the tier keeps is
//! appended in between, like any other entries.

use super::format::Header;
use super::logfile::Step;
use super::tier::Job;
use super::{Placement, Store};
use longshore_common::io::extents::Extents;
use longshore_common::io::{Io, OpenFlags};
use longshore_file::FileError;

impl<P: Placement> Store<P> {
    /// Close the old log, if one was opened, and go on to the new.
    pub(super) fn close_old<IO: Io>(&mut self, io: &mut IO, _x: &mut Extents) {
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
    pub(super) fn open_new<IO: Io>(&mut self, io: &mut IO) {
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
    pub(super) fn write_header<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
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

    /// The new log took the old one's name: open the directory it lies
    /// in, sync it, or close it, as step `step` of the start.
    pub(super) fn settle_new<IO: Io>(&mut self, io: &mut IO, step: Step) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let drives = tier.shape.drives;
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let started = if step == Step::DirOpen {
            let flags = OpenFlags::NONE.with_read(true).with_directory(true);
            Some(tier.files.open(io, log.dir_path(drives), flags))
        } else if step == Step::DirSync {
            log.dir.map(|dir| tier.files.sync(io, dir, false))
        } else {
            log.dir.take().map(|dir| tier.files.close(io, dir))
        };
        match started {
            Some(Ok(ticket)) => {
                tier.jobs[ticket.index() as usize] = Job::Boot;
                log.step = step;
            }
            Some(Err(why)) => tier.fail(io, why),
            None => tier.fail(io, FileError::Stale),
        }
    }
}
