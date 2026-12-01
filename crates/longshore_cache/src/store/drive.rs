// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Driving a store's disk tier from the caller's loop: its completions
//! taken, its waiting writes started, its events given.

use super::logfile::{DiskFiles, Stop};
use super::tier::{DiskState, Job};
use super::{Placement, Store, StoreError};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::{Completion, Io};
use longshore_file::{Event, FileError};

/// What a store's disk tier reports.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum StoreEvent {
    /// The cache files are open and reserved: victims go to disk from
    /// here.
    DiskReady,
    /// A cache file could not be opened or reserved: the store goes on
    /// with its memory tier alone.
    DiskOff {
        /// What the file failed with.
        why: FileError,
    },
    /// The log could not be appended to. The tier gives back the blocks
    /// it keeps and takes no more: the next start finds what the log
    /// said up to here, or starts cold.
    DiskReadOnly {
        /// What the log failed with.
        why: FileError,
    },
    /// A planned stop has ended: the blocks it found in memory are on
    /// disk, every file is synced and the log marked. Nothing more is
    /// written.
    Saved {
        /// Blocks the stop sent to disk; those whose write failed among
        /// them.
        blocks: u32,
    },
    /// A read [`Store::read`] started has ended.
    Read {
        /// The chunk it read into, as `read` returned it.
        chunk: Extent,
        /// Whether the chunk holds the block's bytes. Without it the
        /// block is no longer cached.
        ok: bool,
    },
}

impl<P: Placement> Store<P> {
    /// Open the cache files of the disk tier, one a drive, made if they
    /// are not there, and reserve their bytes. A tier that keeps a log
    /// then takes back the one `files` names, if it is this tier's and of
    /// this boot, and starts its own. [`StoreEvent::DiskReady`] follows,
    /// or [`StoreEvent::DiskOff`].
    ///
    /// A store that keeps a log learns nothing until one of the two has
    /// come: what the log holds is its to say first.
    pub fn open_disk<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        files: &DiskFiles<'_>,
    ) -> Result<(), StoreError> {
        let tier = self.tier.as_mut().ok_or(StoreError::NoDisk)?;
        tier.open(io, x, files)
    }

    /// Take `c` if it is the disk tier's; whether it was.
    pub fn on_completion<IO: Io>(&mut self, io: &mut IO, x: &mut Extents, c: Completion) -> bool {
        let Some(tier) = self.tier.as_mut() else {
            return false;
        };
        if !tier.files.on_completion(io, x, c) {
            return false;
        }
        self.drain(io, x);
        true
    }

    /// Submit what waited for room at the backend, and start the write
    /// of every memory victim that waits to go to disk.
    pub fn poll<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        tier.files.poll(io, x);
        self.drain(io, x);
        self.save_more();
        self.start_demotions(io, x);
        self.log_pump(io, x);
        self.rewrite_pump(io, x);
        self.save_drained(io, x);
        self.restore_more(io, x);
    }

    /// Whether the disk tier has nothing in flight and nothing waiting to
    /// start: no file being opened, no read, no write, nothing its log is
    /// still owed, no log being rewritten, no planned stop under way, no
    /// saved block left for a start to bring back. A store with no disk tier always is.
    #[must_use]
    pub fn at_rest(&self) -> bool {
        let idle = |tier: &super::Tier| {
            // Nothing more is said to the log of a tier in these states,
            // whatever it still owes it.
            let frozen = matches!(
                tier.state,
                DiskState::Off | DiskState::ReadOnly | DiskState::Stopped
            );
            let stopping =
                |log: &super::logfile::Log| matches!(log.stop, Stop::Saving | Stop::Draining);
            // Saved blocks a start has yet to look at, to bring back.
            let restoring = tier.state == DiskState::Ready
                && tier.restored != tier.saved
                && tier.log.as_ref().is_some_and(|log| log.stop == Stop::No);
            let rewriting = |log: &super::logfile::Log| log.re.phase != super::relog::Phase::Idle;
            tier.wanted.len() == 0
                && !restoring
                && !tier.log.as_ref().is_some_and(rewriting)
                && tier.jobs.iter().all(|job| *job == Job::None)
                && (frozen
                    || tier
                        .log
                        .as_ref()
                        .is_none_or(|log| log.fill == 0 && !stopping(log))
                        && tier.disk.due().is_none())
        };
        self.tier.as_ref().is_none_or(idle)
    }

    /// The next thing the disk tier has to report, if any.
    pub fn next_event(&mut self) -> Option<StoreEvent> {
        let tier = self.tier.as_mut()?;
        let event = tier.events.pop()?;
        if matches!(event, StoreEvent::Read { .. }) {
            tier.reads -= 1;
        }
        Some(event)
    }

    /// Every outcome the files have, each to what it was for.
    fn drain<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        while let Some(event) = self.tier.as_mut().and_then(|tier| tier.files.next_event()) {
            let Event::Done {
                ticket,
                file,
                result,
            } = event;
            let Some(tier) = self.tier.as_mut() else {
                return;
            };
            let Some(job) = tier.jobs.get_mut(ticket.index() as usize) else {
                continue;
            };
            match core::mem::replace(job, Job::None) {
                Job::None | Job::Close => {}
                Job::Open { drive } => tier.opened(io, drive, (file, result)),
                Job::Reserve => {
                    if tier.reserved(io, result) {
                        self.files_ready(io);
                    }
                }
                Job::Boot => self.booted(io, x, (file, result)),
                Job::Log => self.log_appended(io, x, result),
                Job::Rebase => self.rewrite_stepped(io, x, (file, result)),
                Job::Mirror => self.rewrite_mirrored(io, x, result),
                Job::Swap => self.rewrite_renamed(io, x, result),
                Job::Stop => self.stop_stepped(io, x, (file, result)),
                Job::Write { disk, chunk } => self.wrote(x, (disk, chunk), result.is_ok()),
                Job::Read { disk, chunk } => self.read_done(io, x, (disk, chunk), result),
            }
        }
    }
}
