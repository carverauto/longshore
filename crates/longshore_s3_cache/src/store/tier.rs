// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The disk tier's files and what is in flight on them: the files opened
//! and reserved, and every write and read started.

use super::disk::Disk;
use super::drive::StoreEvent;
use super::fifo::Fifo;
use super::format::Shape;
use super::logfile::{DiskFiles, Log};
use super::{StoreConfig, StoreError, BATCH_MOST};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::{Io, Limits, OpenFlags};
use longshore_file::{File, FileConfig, FileError, Files};

/// What a store's disk tier is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum DiskState {
    /// The store was planned with no disk tier.
    None,
    /// Its cache files are not opened yet: [`super::Store::open_disk`].
    Closed,
    /// Its cache files are being opened and reserved.
    Opening,
    /// It takes blocks and gives them back.
    Ready,
    /// A cache file could not be opened or reserved: the store goes on
    /// with its memory tier alone.
    Off,
    /// The log could not be appended to: the tier gives back the blocks
    /// it keeps and takes no more, so that the log names no chunk that
    /// is written again.
    ReadOnly,
    /// A planned stop has ended: the memory tier is on disk, every file
    /// synced and the log marked. The tier gives back the blocks it
    /// keeps, and nothing more is written.
    Stopped,
}

/// What an operation of the tier's files is for, by its record.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Job {
    /// Nothing the tier waits for.
    None,
    /// The open of the file of `drive`.
    Open { drive: u32 },
    /// The reserving of a file's bytes.
    Reserve,
    /// The close of a file of a tier that is off.
    Close,
    /// A step of taking the old log back and starting the new.
    Boot,
    /// An append to the log.
    Log,
    /// A step of a new log written to take the place of the one in use:
    /// its making, its header, an append from its own chunk.
    Rebase,
    /// The append to that new log of a record that goes to both.
    Mirror,
    /// Its rename over the log in use.
    Swap,
    /// The open, sync or close of the directory the log lies in, once
    /// the new log has taken the old one's place.
    Settle,
    /// The close of the new log of a rewrite that was given up.
    Unmake,
    /// A step of ending a planned stop: a sync, or the mark.
    Stop,
    /// The write of the block in memory chunk `chunk` to disk chunk
    /// `disk`.
    Write { disk: u32, chunk: Extent },
    /// The read of disk chunk `disk` into memory chunk `chunk`.
    Read { disk: u32, chunk: Extent },
}

pub(crate) struct Tier {
    pub(crate) files: Files,
    /// The open file of each drive.
    pub(super) handles: Box<[Option<File>]>,
    pub(crate) state: DiskState,
    /// Files not yet opened and reserved.
    pub(super) left: u32,
    pub(crate) disk: Disk,
    /// One a record of `files`.
    pub(crate) jobs: Box<[Job]>,
    /// The keys of memory victims whose write the next poll starts.
    pub(crate) wanted: Fifo<u64>,
    /// Writes in flight, and the most there may be.
    pub(crate) writes: u32,
    pub(crate) writes_most: u32,
    /// Reads in flight or ended with their event not yet taken, and the
    /// most there may be.
    pub(crate) reads: u32,
    pub(crate) reads_most: u32,
    pub(crate) events: Fifo<StoreEvent>,
    /// Where a policy names its victims.
    pub(crate) victims: [u32; BATCH_MOST],
    /// The tier's log, when it keeps one.
    pub(crate) log: Option<Log>,
    pub(crate) shape: Shape,
    /// The disk chunks of the blocks a planned stop saved, by their
    /// place in its order: chunk `by_rank[r - 1]` for rank `r`. How many
    /// there are, and how many the start has looked at to bring back.
    pub(crate) by_rank: Box<[u32]>,
    pub(crate) saved: u32,
    pub(crate) restored: u32,
    /// The most reads in flight with which the start still begins
    /// another of its own: requests come first.
    pub(crate) restore_most: u32,
}

impl Tier {
    /// The disk tier `config` plans, its files `files`.
    pub(crate) fn new(config: &StoreConfig, files: FileConfig, limits: &Limits) -> Tier {
        let s = config.sizes;
        let mut disk = Disk::new(s.disk, s.drives, (s.block, config.direct));
        if s.log {
            disk.log();
        }
        Tier {
            files: Files::new(files, limits),
            handles: vec![None; s.drives as usize].into_boxed_slice(),
            state: DiskState::Closed,
            left: 0,
            disk,
            jobs: vec![Job::None; files.tokens() as usize].into_boxed_slice(),
            wanted: Fifo::new(s.writes as usize, 0),
            writes: 0,
            writes_most: s.writes,
            reads: 0,
            reads_most: s.reads,
            // Every read's event, and the tier ready or off.
            events: Fifo::new(s.reads as usize + 1, StoreEvent::DiskReady),
            victims: [0; BATCH_MOST],
            log: s.log.then(|| {
                Log::new(
                    files.path_max(),
                    s.drives,
                    (config.log_most(), config.log_scan()),
                )
            }),
            by_rank: vec![0; if s.save { s.memory as usize } else { 0 }].into_boxed_slice(),
            saved: 0,
            restored: 0,
            restore_most: (s.reads / 2).max(1),
            shape: Shape {
                block: s.block,
                head: config.direct,
                chunks: s.disk,
                drives: s.drives,
            },
        }
    }

    /// The memory chunks the files read into or write from.
    pub(crate) fn flying(&self) -> impl Iterator<Item = Extent> + '_ {
        self.jobs.iter().filter_map(|job| match job {
            Job::Write { chunk, .. } | Job::Read { chunk, .. } => Some(*chunk),
            Job::None
            | Job::Open { .. }
            | Job::Reserve
            | Job::Close
            | Job::Boot
            | Job::Log
            | Job::Rebase
            | Job::Mirror
            | Job::Swap
            | Job::Settle
            | Job::Unmake
            | Job::Stop => None,
        })
    }

    /// Memory victims on their way to disk: waiting for their write, or
    /// being written.
    pub(crate) const fn moving(&self) -> usize {
        self.wanted.len() + self.writes as usize
    }

    /// Open the cache files of `files`, one a drive, and remember its
    /// log.
    pub(crate) fn open<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        files: &DiskFiles<'_>,
    ) -> Result<(), StoreError> {
        if self.state != DiskState::Closed {
            return Err(StoreError::NoDisk);
        }
        let paths = files.drives;
        let own = |(k, path): (usize, &&str)| !paths[..k].contains(path);
        if paths.len() != self.handles.len() || !paths.iter().enumerate().all(own) {
            return Err(StoreError::Drives);
        }
        self.log_at(x, files)?;
        let flags = OpenFlags::NONE
            .with_read(true)
            .with_write(true)
            .with_create(true)
            .with_direct(true);
        (self.state, self.left) = (DiskState::Opening, paths.len() as u32);
        for (drive, path) in paths.iter().enumerate() {
            match self.files.open(io, path, flags) {
                Ok(ticket) => {
                    self.jobs[ticket.index() as usize] = Job::Open {
                        drive: drive as u32,
                    };
                }
                Err(why) => {
                    self.fail(io, why);
                    return Err(StoreError::Drives);
                }
            }
        }
        Ok(())
    }

    /// The log `files` names, for a tier that keeps one, with two chunks
    /// taken for its writes, and one for a new log's. Refused if the tier
    /// keeps a log and is given none, or the other way round; if the log
    /// is one of the cache files, or its path longer than the files
    /// take; or if no three chunks are free.
    fn log_at(&mut self, x: &mut Extents, files: &DiskFiles<'_>) -> Result<(), StoreError> {
        let (Some(log), Some((path, boot, run))) = (self.log.as_mut(), files.log) else {
            let neither = self.log.is_none() && files.log.is_none();
            return if neither {
                Ok(())
            } else {
                Err(StoreError::Drives)
            };
        };
        if files.drives.contains(&path) || !log.name(path) {
            return Err(StoreError::Drives);
        }
        if x.free_count() <= log.buffers.len() {
            return Err(StoreError::Full);
        }
        (log.boot, log.run) = (boot, run);
        log.buffers = [x.take(), x.take()];
        log.re.buffer = x.take();
        // A path the files take has a directory they take.
        for (i, drive) in files.drives.iter().enumerate() {
            log.dir_of(i, drive);
        }
        log.dir_of(files.drives.len(), path);
        Ok(())
    }

    /// The tier is ready: victims go to disk from here.
    pub(crate) fn ready(&mut self) {
        self.state = DiskState::Ready;
        let _: bool = self.events.push(StoreEvent::DiskReady);
    }

    /// A cache file or the log failed with `why` before the tier was
    /// ready: the tier is off, and every file opened so far is closed.
    pub(crate) fn fail<IO: Io>(&mut self, io: &mut IO, why: FileError) {
        if self.state == DiskState::Off {
            return;
        }
        self.state = DiskState::Off;
        let _: bool = self.events.push(StoreEvent::DiskOff { why });
        for drive in 0..self.handles.len() {
            if let Some(file) = self.handles[drive].take() {
                self.close(io, file);
            }
        }
        let logs = self
            .log
            .as_mut()
            .map(|log| [log.file.take(), log.old.take(), log.dir.take()]);
        for file in logs.into_iter().flatten().flatten() {
            self.close(io, file);
        }
    }

    pub(crate) fn close<IO: Io>(&mut self, io: &mut IO, file: File) {
        if let Ok(ticket) = self.files.close(io, file) {
            self.jobs[ticket.index() as usize] = Job::Close;
        }
    }

    /// The open of the file of `drive` ended: reserve its bytes.
    pub(crate) fn opened<IO: Io>(
        &mut self,
        io: &mut IO,
        drive: u32,
        (file, result): (Option<File>, Result<u64, FileError>),
    ) {
        if let Err(why) = result {
            return self.fail(io, why);
        }
        let Some(file) = file else {
            return;
        };
        if self.state != DiskState::Opening {
            // Another file failed while this one was being opened.
            return self.close(io, file);
        }
        self.handles[drive as usize] = Some(file);
        match self
            .files
            .reserve(io, file, (0, self.disk.bytes(drive)), false)
        {
            Ok(ticket) => self.jobs[ticket.index() as usize] = Job::Reserve,
            Err(why) => self.fail(io, why),
        }
    }

    /// The reserving of a file's bytes ended. Whether every file is open
    /// and reserved from here.
    pub(crate) fn reserved<IO: Io>(&mut self, io: &mut IO, result: Result<u64, FileError>) -> bool {
        if self.state != DiskState::Opening {
            return false;
        }
        if let Err(why) = result {
            self.fail(io, why);
            return false;
        }
        self.left -= 1;
        self.left == 0
    }

    /// The open file of `drive`.
    pub(crate) fn drive(&self, drive: u32) -> Option<File> {
        self.handles.get(drive as usize).copied().flatten()
    }

    /// Start the write of memory chunk `chunk` into disk chunk `d`, which
    /// was taken for its block. Whether it started.
    pub(crate) fn write<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        (d, chunk): (u32, Extent),
    ) -> bool {
        let len = self.disk.get(d).map_or(0, |c| c.len);
        let Some(file) = self.handles[self.disk.drive(d) as usize] else {
            return false;
        };
        let at = self.disk.offset(d);
        let Ok(ticket) = self.files.write_at(io, x, file, (chunk, 0, len), at) else {
            return false;
        };
        self.jobs[ticket.index() as usize] = Job::Write { disk: d, chunk };
        self.writes += 1;
        true
    }

    /// Start the read of disk chunk `d` into memory chunk `chunk`. Whether
    /// it started.
    pub(crate) fn read<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        (d, chunk): (u32, Extent),
    ) -> bool {
        let len = self.disk.get(d).map_or(0, |c| c.len);
        let Some(file) = self.handles[self.disk.drive(d) as usize] else {
            return false;
        };
        let at = self.disk.offset(d);
        let Ok(ticket) = self.files.read_at(io, x, file, (chunk, 0, len), at) else {
            return false;
        };
        self.jobs[ticket.index() as usize] = Job::Read { disk: d, chunk };
        self.disk.reading(d, chunk);
        self.reads += 1;
        true
    }
}
