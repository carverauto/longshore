// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A planned stop: what is in memory is written to the disk tier, and the
//! tier is left so that the next start finds it, after a reboot too.
//!
//! The blocks go in the order the policy names them, the most worth
//! having back first, through the tier's own writes and its own log, each
//! marked with the place it had in that order. The store kept room for
//! all of them (`StoreSizes::with_save`), so nothing on disk is given up.
//! The caller owns the clock: when its bound has passed it says so, and
//! no more writes are started.
//!
//! Then every cache file is synced, the log, and the directory each of
//! them lies in; and a mark is appended to the log and synced. A log that
//! ends in that mark names only what is on the drives.

use super::format::{seal, Entry, RECORD_HEAD};
use super::logfile::Stop;
use super::tier::{DiskState, Job};
use super::{Moving, Placement, Store, StoreError, StoreEvent};
use longshore_common::io::extents::Extents;
use longshore_common::io::{Io, OpenFlags};
use longshore_file::{File, FileError};

impl<P: Placement> Store<P> {
    /// Begin a planned stop: write what is in memory to disk, in the
    /// policy's order, and leave the tier marked. [`StoreEvent::Saved`]
    /// follows when it is done; [`StoreEvent::DiskReadOnly`] if a sync or
    /// the mark fails, and the tier is then as a kill would leave it.
    ///
    /// For a store planned to keep room for it, whose tier is ready and
    /// has not been stopped. Blocks still being fetched may be kept while
    /// the stop is writing; from when it has run out of blocks to write,
    /// none is.
    pub fn save<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) -> Result<(), StoreError> {
        let saves = self.cfg.sizes.save;
        let tier = self.tier.as_mut().ok_or(StoreError::NoDisk)?;
        let log = tier.log.as_mut().ok_or(StoreError::NoDisk)?;
        if !saves || tier.state != DiskState::Ready || log.stop != Stop::No {
            return Err(StoreError::NoDisk);
        }
        // The log is told before it hears of a block this stop saves:
        // what an earlier stop saved and no start brought back is a
        // block on disk like any other from here.
        (log.stop, log.owes_saving) = (Stop::Saving, true);
        tier.disk.unrank();
        (tier.saved, tier.restored) = (0, 0);
        self.poll(io, x);
        Ok(())
    }

    /// The time a planned stop was given has passed: no more blocks are
    /// sent to disk. What is being written ends, and the stop goes on to
    /// sync and mark what it has.
    pub fn end_save(&mut self) {
        let log = self.tier.as_mut().and_then(|tier| tier.log.as_mut());
        if let Some(log) = log.filter(|log| log.stop == Stop::Saving) {
            log.stop = Stop::Draining;
        }
    }

    /// Whether a planned stop has begun.
    pub(super) fn stopping(&self) -> bool {
        let log = self.tier.as_ref().and_then(|tier| tier.log.as_ref());
        log.is_some_and(|log| log.stop != Stop::No)
    }

    /// Whether a planned stop has run out of blocks to write, or has
    /// ended: a block that comes now is not kept.
    pub(super) fn stopped(&self) -> bool {
        let log = self.tier.as_ref().and_then(|tier| tier.log.as_ref());
        log.is_some_and(|log| !matches!(log.stop, Stop::No | Stop::Saving))
    }

    /// Send blocks to disk for a planned stop: as many as the tier writes
    /// at once, each with a free chunk to go into, in the policy's order.
    pub(super) fn save_more(&mut self) {
        // A policy names each chunk once: no more are asked for in one
        // go than there are, whatever a policy does.
        for _ in 0..self.owners.len() {
            let Some(tier) = self.tier.as_mut() else {
                return;
            };
            // What waits already has the first of the free chunks.
            let room = tier.moving() < tier.writes_most as usize
                && tier.disk.free_len() > tier.wanted.len();
            let Some(log) = tier.log.as_mut().filter(|log| log.stop == Stop::Saving) else {
                return;
            };
            // Nothing is left in memory: the stop does not wait for a
            // chunk it has no block for.
            if self.in_memory == 0 {
                log.stop = Stop::Draining;
                return;
            }
            if !room {
                return;
            }
            let mut next = [0u32];
            if self.policy.memory_to_save(&mut next) == 0 {
                log.stop = Stop::Draining;
                return;
            }
            let Some(owner) = self.owners.get_mut(next[0] as usize) else {
                continue;
            };
            if owner.key == 0 || owner.moving != Moving::No {
                continue;
            }
            log.rank += 1;
            (owner.rank, owner.moving) = (log.rank, Moving::Queued);
            let _: bool = tier.wanted.push(owner.key);
        }
    }

    /// When a planned stop has no write left in flight and the log has
    /// said all it was owed: begin the syncs.
    pub(super) fn save_drained<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let quiet = tier.moving() == 0 && tier.disk.due().is_none();
        let Some(log) = tier.log.as_mut().filter(|log| log.stop == Stop::Draining) else {
            return;
        };
        // A log that is being rewritten is first put in place, or given
        // up.
        let rewriting = log.re.phase != super::relog::Phase::Idle;
        let idle = quiet && log.fill == 0 && log.flying == 0 && !log.owes_saving && !rewriting;
        if idle && tier.state == DiskState::Ready {
            log.stop = Stop::File(0);
            self.stop_step(io, x);
        }
    }

    /// Start the operation of the step a planned stop is at.
    fn stop_step<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let drive = |i: u32| tier.drive(i);
        let Some(log) = tier.log.as_ref() else {
            return;
        };
        let started = match log.stop {
            Stop::File(i) => drive(i).map(|file| tier.files.sync(io, file, false)),
            Stop::LogSync | Stop::MarkSync => log.file.map(|file| tier.files.sync(io, file, false)),
            Stop::DirOpen(i) => {
                let flags = OpenFlags::NONE.with_read(true).with_directory(true);
                Some(tier.files.open(io, log.dir_path(i), flags))
            }
            Stop::DirSync(_) => log.dir.map(|dir| tier.files.sync(io, dir, false)),
            Stop::DirClose(_) => log.dir.map(|dir| tier.files.close(io, dir)),
            Stop::Mark => {
                let chunk = log.buffers[log.filling];
                let file = log.file;
                chunk.zip(file).map(|(buffer, file)| {
                    let len = RECORD_HEAD + Entry::Mark.len();
                    let record = &mut io.buf(buffer.buf())[..len];
                    Entry::Mark.put(&mut record[RECORD_HEAD..]);
                    seal(record);
                    tier.files
                        .write_at(io, x, file, (buffer, 0, len as u32), log.off)
                })
            }
            Stop::No | Stop::Saving | Stop::Draining | Stop::Done | Stop::Failed => return,
        };
        match started {
            Some(Ok(ticket)) => tier.jobs[ticket.index() as usize] = Job::Stop,
            Some(Err(why)) => self.stop_failed(why),
            None => self.stop_failed(FileError::Stale),
        }
    }

    /// A step of a planned stop ended: take the next, or the stop is
    /// done.
    pub(super) fn stop_stepped<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        (file, result): (Option<File>, Result<u64, FileError>),
    ) {
        if let Err(why) = result {
            return self.stop_failed(why);
        }
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let drives = tier.shape.drives;
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        log.stop = match log.stop {
            Stop::File(i) if i + 1 < drives => Stop::File(i + 1),
            Stop::File(_) => Stop::LogSync,
            Stop::LogSync => Stop::DirOpen(0),
            Stop::DirOpen(i) => {
                log.dir = file;
                Stop::DirSync(i)
            }
            Stop::DirSync(i) => Stop::DirClose(i),
            // The directory of each cache file, and then the log's.
            Stop::DirClose(i) if i < drives => {
                log.dir = None;
                Stop::DirOpen(i + 1)
            }
            Stop::DirClose(_) => {
                log.dir = None;
                Stop::Mark
            }
            Stop::Mark => {
                log.off += (RECORD_HEAD + Entry::Mark.len()) as u64;
                Stop::MarkSync
            }
            Stop::MarkSync => {
                tier.state = DiskState::Stopped;
                let blocks = log.rank;
                let _: bool = tier.events.push(StoreEvent::Saved { blocks });
                Stop::Done
            }
            other @ (Stop::No | Stop::Saving | Stop::Draining | Stop::Done | Stop::Failed) => other,
        };
        self.stop_step(io, x);
    }

    /// A sync or the mark of a planned stop failed with `why`: the stop
    /// ends with no mark, and the tier takes no more blocks.
    fn stop_failed(&mut self, why: FileError) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        if let Some(log) = tier.log.as_mut() {
            log.stop = Stop::Failed;
        }
        tier.state = DiskState::ReadOnly;
        let _: bool = tier.events.push(StoreEvent::DiskReadOnly { why });
    }
}
