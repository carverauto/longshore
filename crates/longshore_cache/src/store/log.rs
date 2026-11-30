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
//! appended: one write in flight, and each write one record.

use super::disk::{DiskChunk, Due};
use super::format::{seal, Entry, RECORD_HEAD};
use super::logfile::Step;
use super::tier::{DiskState, Job};
use super::{Placement, Store, StoreEvent, BLOCKS_MOST};
use longshore_common::io::extents::Extents;
use longshore_common::io::Io;
use longshore_file::FileError;

impl<P: Placement> Store<P> {
    /// Write what the tier's chunks owe the log into the buffer being
    /// filled, as far as it has room, and append the buffer if none is
    /// being appended.
    pub(super) fn log_pump<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        self.log_fill(io);
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        // A tier that went off while it wrote its new log leaves it
        // unfinished, under its temporary name: the old one stays.
        let off = tier.state == DiskState::Off;
        if off || log.flying > 0 || !matches!(log.step, Step::Base | Step::Run) {
            return;
        }
        if log.fill == 0 {
            // Nothing more to say: a new log that holds all the tier
            // keeps takes the old one's place.
            if log.step == Step::Base {
                self.log_whole(io);
            }
            return;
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
                (log.flying, log.fill) = (len, 0);
                log.filling = 1 - log.filling;
            }
            Err(why) => self.log_failed(io, why),
        }
    }

    /// Entries for the chunks at the front of the queue, into the buffer
    /// being filled, until one does not fit.
    fn log_fill<IO: Io>(&mut self, io: &mut IO) {
        let most = self.cfg.block() as usize - RECORD_HEAD;
        loop {
            let Some(tier) = self.tier.as_mut() else {
                return;
            };
            let Some(log) = tier.log.as_mut() else {
                return;
            };
            // A log that failed, or that a planned stop has marked, is said
            // nothing more; nor is one of a tier that is off.
            let frozen = matches!(
                tier.state,
                DiskState::Off | DiskState::ReadOnly | DiskState::Stopped
            );
            if !matches!(log.step, Step::Base | Step::Run) || frozen {
                return;
            }
            let Some(buffer) = log.buffers[log.filling] else {
                return;
            };
            let out = &mut io.buf(buffer.buf())[RECORD_HEAD + log.fill..RECORD_HEAD + most];
            if log.owes_saving {
                // Before any block the stop saves.
                let Some(written) = put(out, &[Entry::Saving]) else {
                    return;
                };
                (log.fill, log.owes_saving) = (log.fill + written, false);
                continue;
            }
            let Some((d, due)) = tier.disk.due() else {
                return;
            };
            let written = match due {
                Due::Nothing => Some(0),
                Due::Free => put(out, &[Entry::Free { chunk: d }]),
                Due::Add(chunk) => {
                    let path = self.paths.get(chunk.path);
                    let named = Entry::Path {
                        slot: chunk.path,
                        size: path.size,
                        origin: path.origin,
                        etag: path.etag(),
                        key: self.paths.key(chunk.path),
                    };
                    let added = added(d, &chunk);
                    // The object the slot is of goes before the first
                    // block of it.
                    let entries = [named, added];
                    put(out, &entries[usize::from(path.logged)..])
                }
            };
            let Some(written) = written else {
                return;
            };
            if let Due::Add(chunk) = due {
                self.paths.get_mut(chunk.path).logged = true;
            }
            log.fill += written;
            tier.disk.told(log.filling);
        }
    }

    /// An append to the log ended.
    ///
    /// Well: the chunks its record freed are free. Not well: the log may
    /// end in half a record, and nothing may be appended behind that, so
    /// the tier takes no more blocks.
    pub(super) fn log_appended<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        result: Result<u64, FileError>,
    ) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(log) = tier.log.as_mut() else {
            return;
        };
        let len = core::mem::take(&mut log.flying);
        if let Err(why) = result {
            return self.log_failed(io, why);
        }
        log.off += len as u64;
        self.counts.log_appends += 1;
        // The buffer that was appended is the one not being filled.
        tier.disk.appended(1 - log.filling);
        self.log_pump(io, x);
    }

    /// The log could not be appended to. A tier that runs takes no more
    /// blocks; one that was still writing what it keeps into a new log
    /// is off, and the old log, not yet renamed over, stays the true one.
    fn log_failed<IO: Io>(&mut self, io: &mut IO, why: FileError) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        if tier.state != DiskState::Ready {
            return tier.fail(io, why);
        }
        tier.state = DiskState::ReadOnly;
        let _: bool = tier.events.push(StoreEvent::DiskReadOnly { why });
    }
}

/// What the log is told of the block disk chunk `d` keeps: that it is
/// there, or, for a block a planned stop saved, that and its place.
fn added(d: u32, chunk: &DiskChunk) -> Entry<'static> {
    let block = (chunk.key & (BLOCKS_MOST - 1)) as u32;
    match chunk.rank {
        0 => Entry::Add {
            slot: chunk.path,
            block,
            chunk: d,
            len: chunk.len,
            crc: chunk.crc,
        },
        rank => Entry::Saved {
            slot: chunk.path,
            block,
            chunk: d,
            len: chunk.len,
            crc: chunk.crc,
            rank,
        },
    }
}

/// Write `entries` at the start of `out`: the bytes they took, or `None`,
/// and nothing written that counts, if they do not all fit.
fn put(out: &mut [u8], entries: &[Entry<'_>]) -> Option<usize> {
    let len: usize = entries.iter().map(Entry::len).sum();
    if len > out.len() {
        return None;
    }
    let mut at = 0;
    for entry in entries {
        entry.put(&mut out[at..]);
        at += entry.len();
    }
    Some(len)
}
