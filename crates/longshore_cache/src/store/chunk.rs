// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One chunk of a disk tier, as its table keeps it: what it holds, what
//! is in flight on it, and what it still owes the log.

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
pub(super) const NONE: u32 = u32::MAX;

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
    /// That read is the store's own, to move a saved block back to
    /// memory; and whether a request has asked for the block meanwhile,
    /// and waits for the read's event.
    pub(crate) restoring: bool,
    pub(crate) joined: bool,
    /// The log, as far as it is written into a buffer, says this chunk
    /// holds its block.
    pub(crate) logged: bool,
    /// The chunk waits in the queue of what the log is owed.
    pub(crate) queued: bool,
    /// The entry that frees the chunk is in a buffer not yet appended.
    pub(crate) freeing: bool,
    /// A log being written to take the place of the one in use has been
    /// told that this chunk holds its block. It means something only for
    /// a chunk the cursor of that rewrite has passed.
    pub(crate) based: bool,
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

pub(super) const FREE: DiskChunk = DiskChunk {
    state: Use::Free,
    key: 0,
    path: 0,
    len: 0,
    crc: 0,
    rank: 0,
    reading: None,
    restoring: false,
    joined: false,
    logged: false,
    queued: false,
    freeing: false,
    based: false,
    next: NONE,
};
