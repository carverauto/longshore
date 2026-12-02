// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the tier's chunks owe the log, put into its buffer as entries:
//! and, while a new log is written to take the place of the one in use,
//! into that one's own chunk too, for the chunks its cursor has passed.

use super::disk::{DiskChunk, Due};
use super::format::{Entry, RECORD_HEAD};
use super::logfile::Step;
use super::tier::DiskState;
use super::{Placement, Store, BLOCKS_MOST};
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;

/// Where entries go: in the buffer of the log in use that is being
/// filled, and, while a new log is written beside it, in that one's own
/// chunk.
#[derive(Clone, Copy)]
struct Room {
    buffer: Extent,
    at: usize,
    room: usize,
    /// The new log's chunk, while what the log in use is told of a chunk
    /// its cursor has passed goes there too.
    beside: Option<Extent>,
    at_beside: usize,
    room_beside: usize,
}

impl Room {
    /// Whether `entries` fit in the buffer, and `more` in the new log's
    /// chunk if it is given them.
    fn fits(&self, entries: &[Entry<'_>], more: Option<&[Entry<'_>]>) -> bool {
        let len = |all: &[Entry<'_>]| all.iter().map(Entry::len).sum::<usize>();
        len(entries) <= self.room && more.is_none_or(|all| len(all) <= self.room_beside)
    }

    /// Write `entries` into the buffer, and `more` into the new log's
    /// chunk: the bytes each took. They fit.
    fn put<IO: Io>(
        &self,
        io: &mut IO,
        entries: &[Entry<'_>],
        more: Option<&[Entry<'_>]>,
    ) -> (usize, usize) {
        let told = put(&mut io.buf(self.buffer.buf())[self.at..], entries);
        let beside = self
            .beside
            .zip(more)
            .and_then(|(chunk, all)| put(&mut io.buf(chunk.buf())[self.at_beside..], all));
        (told.unwrap_or(0), beside.unwrap_or(0))
    }
}

impl<P: Placement> Store<P> {
    /// Entries for the chunks at the front of the queue, into the buffer
    /// being filled, until one does not fit.
    pub(super) fn log_fill<IO: Io>(&mut self, io: &mut IO) {
        // Each chunk owes one thing at a time, and a stop one more.
        for _ in 0..=self.cfg.disk() {
            if !self.log_tell(io) {
                break;
            }
        }
    }

    /// Where entries go now. `None` for a log that is said nothing: one
    /// that failed, one a planned stop has marked, one of a tier that is
    /// off or has not taken the old log back.
    fn log_room(&self) -> Option<Room> {
        let block = self.cfg.block() as usize;
        let tier = self.tier.as_ref()?;
        let log = tier.log.as_ref()?;
        let frozen = matches!(
            tier.state,
            DiskState::Off | DiskState::ReadOnly | DiskState::Stopped
        );
        if !matches!(log.step, Step::Base | Step::Run) || frozen {
            return None;
        }
        Some(Room {
            buffer: log.buffers[log.filling]?,
            at: RECORD_HEAD + log.fill,
            room: block - RECORD_HEAD - log.fill,
            beside: log.re.buffer.filter(|_| log.re.mirrors()),
            at_beside: log.re.at(block),
            room_beside: log.re.room(block),
        })
    }

    /// The entries for what is owed first: that a planned stop begins,
    /// or what the chunk at the front of the queue owes. `false` if
    /// nothing is owed, or what is owed does not fit for now.
    fn log_tell<IO: Io>(&mut self, io: &mut IO) -> bool {
        let Some(room) = self.log_room() else {
            return false;
        };
        let Some(tier) = self.tier.as_mut() else {
            return false;
        };
        let Some(log) = tier.log.as_mut() else {
            return false;
        };
        if log.owes_saving {
            // Before any block the stop saves; and the new log hears it,
            // for the blocks an earlier stop saved that it has named.
            let saving = [Entry::Saving];
            if !room.fits(&saving, room.beside.map(|_| &saving[..])) {
                return false;
            }
            let (told, beside) = room.put(io, &saving, Some(&saving));
            (log.fill, log.re.fill) = (log.fill + told, log.re.fill + beside);
            log.owes_saving = false;
            return true;
        }
        let Some((d, due)) = tier.disk.due() else {
            return false;
        };
        let told = match due {
            Due::Nothing => Some((0, 0)),
            Due::Free => self.tell_free(io, room, d),
            Due::Add(chunk) => self.tell_add(io, room, (d, chunk)),
        };
        let Some((told, beside)) = told else {
            return false;
        };
        let Some(after) = self.tier.as_mut() else {
            return false;
        };
        if let Some(filled) = after.log.as_mut() {
            (filled.fill, filled.re.fill) = (filled.fill + told, filled.re.fill + beside);
            after.disk.told(filled.filling);
        }
        true
    }

    /// Chunk `d` is free: the bytes that took in the log's buffer, and
    /// in a new log's chunk if that log named the chunk. `None` if it
    /// does not fit.
    fn tell_free<IO: Io>(&mut self, io: &mut IO, room: Room, d: u32) -> Option<(usize, usize)> {
        let tier = self.tier.as_mut()?;
        let free = [Entry::Free { chunk: d }];
        let too = (room.beside.is_some() && tier.disk.is_based(d)).then_some(&free[..]);
        if !room.fits(&free, too) {
            return None;
        }
        if room.beside.is_some() {
            tier.disk.unbase(d);
        }
        Some(room.put(io, &free, too))
    }

    /// Chunk `d` keeps the block of `chunk`: the bytes that took in the
    /// log's buffer, and in a new log's chunk if its cursor has passed
    /// the chunk. `None` if it does not fit.
    fn tell_add<IO: Io>(
        &mut self,
        io: &mut IO,
        room: Room,
        (d, chunk): (u32, DiskChunk),
    ) -> Option<(usize, usize)> {
        let tier = self.tier.as_mut()?;
        let log = tier.log.as_ref()?;
        let path = self.paths.get(chunk.path);
        let named = Entry::Path {
            slot: chunk.path,
            size: path.size,
            origin: path.origin,
            etag: path.etag(),
            key: self.paths.key(chunk.path),
            heads: self.paths.heads(chunk.path),
        };
        // The object the slot is of goes before the first block of it:
        // in the log in use if that has not named it, and in a new one,
        // which names less, if that has not.
        let entries = [named, added(d, &chunk)];
        let new = path.named == log.re.attempt;
        let old = if log.re.both() {
            new
        } else {
            path.named >= log.seq
        };
        let said = &entries[usize::from(old)..];
        let passed = room.beside.is_some() && tier.disk.is_passed(d);
        let too = passed.then_some(&entries[usize::from(new)..]);
        if !room.fits(said, too) {
            return None;
        }
        let told = room.put(io, said, too);
        let number = if passed || log.re.both() {
            log.re.attempt
        } else {
            path.named.max(log.seq)
        };
        self.paths.get_mut(chunk.path).named = number;
        if passed {
            tier.disk.base(d);
        }
        Some(told)
    }
}

/// What the log is told of the block disk chunk `d` keeps: that it is
/// there, or, for a block a planned stop saved, that and its place.
pub(super) fn added(d: u32, chunk: &DiskChunk) -> Entry<'static> {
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
pub(super) fn put(out: &mut [u8], entries: &[Entry<'_>]) -> Option<usize> {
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

#[cfg(test)]
#[path = "tell_tests.rs"]
mod tests;
