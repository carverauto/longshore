// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The disk tier's books: what each of its chunks holds, which are free,
//! where in which cache file each lies, and, when the tier keeps a log,
//! what each still owes the log. A table of fixed size, made once; it
//! does no I/O.
//!
//! With a log a chunk is not free the moment its block is dropped. The
//! log named the chunk for that block, so it must say the chunk is freed,
//! and that entry must be appended, before the chunk is written again:
//! otherwise a store that takes the log back would find the old block's
//! name on the new block's bytes.

use longshore_common::io::extents::Extent;

/// What a disk chunk is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Use {
    /// It holds nothing, and is one of the free.
    Free,
    /// A block is being written into it; the block is still in memory.
    Writing,
    /// It holds a block, which the index names.
    Kept,
    /// Its block was dropped while a read of it was in flight: it is free
    /// when that read has ended, and not before, so that the read is not
    /// of another block's bytes.
    Doomed,
    /// Its block was dropped, and the log still names it: it is free when
    /// the log has been told, and that has been appended.
    Dropped,
}

/// What the chunk at the front of the queue owes the log.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Due {
    /// That it holds this block.
    Add(DiskChunk),
    /// That it holds nothing any more.
    Free,
    /// Nothing: its block was dropped before the log heard of it.
    Nothing,
}

/// No chunk: the end of a list.
const NONE: u32 = u32::MAX;

/// One chunk of the disk tier.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct DiskChunk {
    pub(crate) state: Use,
    /// The key of the block it holds or is being written with.
    pub(crate) key: u64,
    /// The slot of that block's path.
    pub(crate) path: u32,
    /// Bytes written: the block's, up to a whole number of sectors.
    pub(crate) len: u32,
    /// The CRC-32C of those bytes.
    pub(crate) crc: u32,
    /// For a block a planned stop saved from memory: which it was of
    /// those it wrote, from 1. 0 for any other.
    pub(crate) rank: u32,
    /// The memory chunk a read in flight is filling.
    pub(crate) reading: Option<Extent>,
    /// The log, as far as it is written into a buffer, says this chunk
    /// holds its block.
    pub(crate) logged: bool,
    /// The chunk waits in the queue of what the log is owed.
    pub(crate) queued: bool,
    /// The entry that frees the chunk is in a buffer not yet appended.
    pub(crate) freeing: bool,
    /// The chunk behind this one in the list it is in.
    pub(super) next: u32,
}

impl DiskChunk {
    /// A block to write: of `key` of the path in slot `path`, its first
    /// `len` bytes with the CRC-32C `crc`.
    pub(crate) const fn block(key: u64, path: u32, (len, crc): (u32, u32)) -> DiskChunk {
        DiskChunk {
            state: Use::Writing,
            key,
            path,
            len,
            crc,
            ..FREE
        }
    }
}

const FREE: DiskChunk = DiskChunk {
    state: Use::Free,
    key: 0,
    path: 0,
    len: 0,
    crc: 0,
    rank: 0,
    reading: None,
    logged: false,
    queued: false,
    freeing: false,
    next: NONE,
};

/// The chunks of a disk tier, striped over its drives' files.
pub(crate) struct Disk {
    pub(super) chunks: Box<[DiskChunk]>,
    /// Free chunks; the first `free_len` entries are a stack.
    pub(super) free: Box<[u32]>,
    pub(super) free_len: usize,
    pub(super) drives: u32,
    pub(super) block: u32,
    /// Bytes at the start of each file before its first chunk.
    pub(super) head: u32,
    /// Whether the tier keeps a log.
    pub(super) logging: bool,
    /// The chunks that owe the log an entry, first in first out: the
    /// first and the last.
    pub(super) queue: (u32, u32),
    /// For each of the log's two buffers, the chunks whose freeing is
    /// written into it: the first of a list.
    pub(super) freeing: [u32; 2],
}

impl Disk {
    /// `chunks` chunks of `block` bytes over `drives` files, each file
    /// with `head` bytes before its first chunk; every chunk free.
    pub(crate) fn new(chunks: u32, drives: u32, (block, head): (u32, u32)) -> Disk {
        Disk {
            chunks: vec![FREE; chunks as usize].into_boxed_slice(),
            // Popped from the end: chunk 0 first.
            free: (0..chunks).rev().collect(),
            free_len: chunks as usize,
            drives,
            block,
            head,
            logging: false,
            queue: (NONE, NONE),
            freeing: [NONE; 2],
        }
    }

    /// The tier keeps a log from here.
    pub(crate) fn log(&mut self) {
        self.logging = true;
    }

    /// Every chunk free and nothing owed, as when the tier was made.
    pub(crate) fn clear(&mut self) {
        self.chunks.fill(FREE);
        self.free_len = 0;
        (self.queue, self.freeing) = ((NONE, NONE), [NONE; 2]);
        for d in (0..self.chunks.len() as u32).rev() {
            self.free[self.free_len] = d;
            self.free_len += 1;
        }
    }

    /// Chunks of the tier.
    pub(crate) const fn len(&self) -> usize {
        self.chunks.len()
    }

    /// Chunks free.
    pub(crate) const fn free_len(&self) -> usize {
        self.free_len
    }

    /// The file chunk `d` lies in: chunks go round the drives in turn.
    pub(crate) const fn drive(&self, d: u32) -> u32 {
        d % self.drives
    }

    /// Where in its file chunk `d` starts: behind the file's head.
    pub(crate) const fn offset(&self, d: u32) -> u64 {
        self.head as u64 + (d / self.drives) as u64 * self.block as u64
    }

    /// The bytes the file of `drive` holds: its head, and its share of
    /// the chunks.
    pub(crate) fn bytes(&self, drive: u32) -> u64 {
        let all = self.chunks.len() as u64;
        let places = (all.saturating_sub(u64::from(drive))).div_ceil(u64::from(self.drives));
        u64::from(self.head) + places * u64::from(self.block)
    }

    pub(crate) fn get(&self, d: u32) -> Option<&DiskChunk> {
        self.chunks.get(d as usize)
    }

    /// For the tests of the check at rest, which write books no call
    /// leaves behind.
    #[cfg(test)]
    pub(crate) fn get_mut(&mut self, d: u32) -> &mut DiskChunk {
        &mut self.chunks[d as usize]
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (u32, &DiskChunk)> + '_ {
        self.chunks.iter().enumerate().map(|(d, c)| (d as u32, c))
    }

    /// A free chunk, to write `block` into: it is `Writing` from here.
    pub(crate) fn take(&mut self, block: DiskChunk) -> Option<u32> {
        let top = self.free_len.checked_sub(1)?;
        let d = self.free[top];
        self.free_len = top;
        self.chunks[d as usize] = DiskChunk {
            state: Use::Writing,
            ..block
        };
        // A deliberate bug the explorations must find: the log is owed a
        // block's place when its write starts, not when it has ended.
        #[cfg(longshore_mutant = "cache_log_before_write")]
        if self.logging {
            self.enqueue(d);
        }
        Some(d)
    }

    /// The write into chunk `d` ended well: the index names it now, and
    /// a log is owed that.
    pub(crate) fn keep(&mut self, d: u32) {
        self.chunks[d as usize].state = Use::Kept;
        #[cfg(not(longshore_mutant = "cache_log_before_write"))]
        if self.logging {
            self.enqueue(d);
        }
    }

    /// A read of chunk `d` into `chunk` has started.
    pub(crate) fn reading(&mut self, d: u32, chunk: Extent) {
        self.chunks[d as usize].reading = Some(chunk);
    }

    /// Chunk `d` holds nothing any more. It is free now, or when the read
    /// of it that is in flight has ended, or when the log has been told.
    pub(crate) fn give(&mut self, d: u32) {
        let chunk = &mut self.chunks[d as usize];
        match chunk.state {
            Use::Free | Use::Doomed | Use::Dropped => {}
            // Never kept: the log never heard of it.
            Use::Writing => self.free_now(d),
            Use::Kept if chunk.reading.is_some() => chunk.state = Use::Doomed,
            Use::Kept => self.dropped(d),
        }
    }

    /// The read of chunk `d` ended.
    pub(crate) fn read_done(&mut self, d: u32) {
        self.chunks[d as usize].reading = None;
        if self.chunks[d as usize].state == Use::Doomed {
            self.dropped(d);
        }
    }

    /// Chunk `d`, which kept a block and is not being read, holds nothing
    /// any more: free if no log names it, and otherwise the log's to
    /// free.
    fn dropped(&mut self, d: u32) {
        let chunk = &mut self.chunks[d as usize];
        if !chunk.logged && !chunk.queued {
            return self.free_now(d);
        }
        chunk.state = Use::Dropped;
        if !chunk.queued {
            self.enqueue(d);
        }
    }

    fn free_now(&mut self, d: u32) {
        self.chunks[d as usize] = FREE;
        self.free[self.free_len] = d;
        self.free_len += 1;
    }

    fn enqueue(&mut self, d: u32) {
        (self.chunks[d as usize].queued, self.chunks[d as usize].next) = (true, NONE);
        match self.queue.1 {
            NONE => self.queue = (d, d),
            last => {
                self.chunks[last as usize].next = d;
                self.queue.1 = d;
            }
        }
    }

    /// The chunk at the front of the queue, and what it owes the log.
    #[cfg_attr(
        longshore_mutant = "cache_log_before_write",
        expect(
            unreachable_patterns,
            reason = "the deliberate bug takes a state out of the arm that lists every other"
        )
    )]
    pub(crate) fn due(&self) -> Option<(u32, Due)> {
        let chunk = self.chunks.get(self.queue.0 as usize)?;
        let due = match chunk.state {
            Use::Kept => Due::Add(*chunk),
            #[cfg(longshore_mutant = "cache_log_before_write")]
            Use::Writing => Due::Add(*chunk),
            Use::Dropped if chunk.logged => Due::Free,
            Use::Dropped | Use::Doomed | Use::Free | Use::Writing => Due::Nothing,
        };
        Some((self.queue.0, due))
    }

    /// What the chunk at the front of the queue owed is written into the
    /// log's buffer `buffer`, or it owed nothing: it leaves the queue.
    #[cfg_attr(
        longshore_mutant = "cache_log_before_write",
        expect(
            unreachable_patterns,
            reason = "the deliberate bug takes a state out of the arm that lists every other"
        )
    )]
    pub(crate) fn told(&mut self, buffer: usize) {
        let d = self.queue.0;
        let Some(chunk) = self.chunks.get_mut(d as usize) else {
            return;
        };
        self.queue.0 = chunk.next;
        if chunk.next == NONE {
            self.queue.1 = NONE;
        }
        (chunk.queued, chunk.next) = (false, NONE);
        match chunk.state {
            Use::Kept => chunk.logged = true,
            #[cfg(longshore_mutant = "cache_log_before_write")]
            Use::Writing => chunk.logged = true,
            Use::Dropped if chunk.logged => {
                (chunk.freeing, chunk.next) = (true, self.freeing[buffer]);
                self.freeing[buffer] = d;
            }
            Use::Dropped => self.free_now(d),
            // Being read: free when the read has ended.
            Use::Doomed | Use::Free | Use::Writing => {}
        }
    }

    /// The log's buffer `buffer` is appended: the chunks it freed are
    /// free.
    pub(crate) fn appended(&mut self, buffer: usize) {
        let mut d = core::mem::replace(&mut self.freeing[buffer], NONE);
        // No list is longer than the table.
        for _ in 0..self.chunks.len() {
            let Some(chunk) = self.chunks.get(d as usize) else {
                return;
            };
            let next = chunk.next;
            self.free_now(d);
            d = next;
        }
    }

    /// Chunk `d` keeps `block`, as a log that was taken back says: it is
    /// no longer one of the free. `false`, and nothing changed, if it is
    /// not free or there is no such chunk.
    pub(crate) fn restore(&mut self, d: u32, block: DiskChunk) -> bool {
        let free = |c: &DiskChunk| c.state == Use::Free;
        if !self.chunks.get(d as usize).is_some_and(free) {
            return false;
        }
        self.chunks[d as usize] = DiskChunk {
            state: Use::Kept,
            ..block
        };
        true
    }

    /// Chunk `d`, which a log that was taken back said keeps a block,
    /// keeps none, as the log says later. `false` if it kept none.
    pub(crate) fn forget(&mut self, d: u32) -> bool {
        let kept = |c: &DiskChunk| c.state == Use::Kept;
        if !self.chunks.get(d as usize).is_some_and(kept) {
            return false;
        }
        self.chunks[d as usize] = FREE;
        true
    }

    /// A log was taken back with [`Disk::restore`] and [`Disk::forget`]:
    /// the free chunks are those that keep nothing, lowest first, and
    /// every chunk that keeps a block owes the new log that.
    pub(crate) fn restored(&mut self) {
        self.free_len = 0;
        self.queue = (NONE, NONE);
        for d in (0..self.chunks.len() as u32).rev() {
            if self.chunks[d as usize].state == Use::Free {
                self.free[self.free_len] = d;
                self.free_len += 1;
            }
        }
        for d in 0..self.chunks.len() as u32 {
            if self.chunks[d as usize].state == Use::Kept {
                self.enqueue(d);
            }
        }
    }
}

#[cfg(test)]
#[path = "disk_tests.rs"]
mod tests;
