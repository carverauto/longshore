// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The disk tier's books: what each of its chunks holds, which are free,
//! and where in which cache file each lies. A table of fixed size, made
//! once; it does no I/O.

use longshore_common::io::extents::Extent;

/// What a disk chunk is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
}

/// One chunk of the disk tier.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
    /// The memory chunk a read in flight is filling.
    pub(crate) reading: Option<Extent>,
}

const FREE: DiskChunk = DiskChunk {
    state: Use::Free,
    key: 0,
    path: 0,
    len: 0,
    crc: 0,
    reading: None,
};

/// The chunks of a disk tier, striped over its drives' files.
pub(crate) struct Disk {
    chunks: Box<[DiskChunk]>,
    /// Free chunks; the first `free_len` entries are a stack.
    free: Box<[u32]>,
    free_len: usize,
    drives: u32,
    block: u32,
}

impl Disk {
    /// `chunks` chunks of `block` bytes over `drives` files, every chunk
    /// free.
    pub(crate) fn new(chunks: u32, drives: u32, block: u32) -> Disk {
        Disk {
            chunks: vec![FREE; chunks as usize].into_boxed_slice(),
            // Popped from the end: chunk 0 first.
            free: (0..chunks).rev().collect(),
            free_len: chunks as usize,
            drives,
            block,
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

    /// Where in its file chunk `d` starts.
    pub(crate) const fn offset(&self, d: u32) -> u64 {
        (d / self.drives) as u64 * self.block as u64
    }

    /// The bytes the file of `drive` holds: its share of the chunks.
    pub(crate) fn bytes(&self, drive: u32) -> u64 {
        let all = self.chunks.len() as u64;
        let places = (all.saturating_sub(u64::from(drive))).div_ceil(u64::from(self.drives));
        places * u64::from(self.block)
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
        Some(d)
    }

    /// The write into chunk `d` ended well: the index names it now.
    pub(crate) fn keep(&mut self, d: u32) {
        self.chunks[d as usize].state = Use::Kept;
    }

    /// A read of chunk `d` into `chunk` has started.
    pub(crate) fn reading(&mut self, d: u32, chunk: Extent) {
        self.chunks[d as usize].reading = Some(chunk);
    }

    /// Chunk `d` holds nothing any more: it is free, now or when the read
    /// of it that is in flight has ended.
    pub(crate) fn give(&mut self, d: u32) {
        let chunk = &mut self.chunks[d as usize];
        if chunk.state == Use::Free || chunk.state == Use::Doomed {
            return;
        }
        if chunk.reading.is_some() {
            chunk.state = Use::Doomed;
            return;
        }
        self.free_now(d);
    }

    /// The read of chunk `d` ended.
    pub(crate) fn read_done(&mut self, d: u32) {
        self.chunks[d as usize].reading = None;
        if self.chunks[d as usize].state == Use::Doomed {
            self.free_now(d);
        }
    }

    fn free_now(&mut self, d: u32) {
        self.chunks[d as usize] = FREE;
        self.free[self.free_len] = d;
        self.free_len += 1;
    }
}

#[cfg(test)]
#[path = "disk_tests.rs"]
mod tests;
