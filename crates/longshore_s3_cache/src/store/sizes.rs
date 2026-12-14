// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! How large a store is, and its share of the backend.

use crate::ConfigError;
use longshore_common::io::extents::Extents;
use longshore_common::io::Limits;
use longshore_file::{FileConfig, FileSizes};

/// The smallest and the largest block, and the block unless set.
pub const BLOCK_MIN: u32 = 64 << 10;
/// See [`BLOCK_MIN`].
pub const BLOCK_MOST: u32 = 16 << 20;
/// See [`BLOCK_MIN`].
pub const BLOCK_DEFAULT: u32 = 1 << 20;

/// The longest object key a store keeps, in bytes: S3's own limit.
pub const KEY_MOST: u32 = 1024;

/// Bytes of the headers that describe an object a store keeps, unless
/// set: S3's 2 KiB of user metadata and the standard headers beside it.
pub const HEADERS_DEFAULT: u32 = 4096;
/// The most bytes of describing headers a store keeps a path.
pub const HEADERS_MOST: u32 = 60 * 1024;

/// Reads of the disk tier in flight at once, unless set.
pub const DISK_READS_DEFAULT: u32 = 16;
/// Writes to the disk tier in flight at once, unless set.
pub const DISK_WRITES_DEFAULT: u32 = 8;

/// Chunks of the memory tier's class a log takes for itself: one it
/// fills while the other is appended, and one a new log is written from
/// while it takes the place of one that has grown.
pub(crate) const LOG_CHUNKS: u32 = 3;

/// The counts a store is planned with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StoreSizes {
    pub(crate) memory: u32,
    pub(crate) paths: u32,
    pub(crate) key_max: u32,
    pub(crate) heads_max: u32,
    /// Whether `heads_max` was set, not the default.
    pub(crate) heads_set: bool,
    pub(crate) block: u32,
    pub(crate) seed: u64,
    /// Chunks of the disk tier; 0 for none.
    pub(crate) disk: u32,
    pub(crate) drives: u32,
    pub(crate) reads: u32,
    pub(crate) writes: u32,
    pub(crate) log: bool,
    /// The length past which a log is rewritten; `None` for the plan's
    /// own.
    pub(crate) log_most: Option<u64>,
    /// Chunks a rewrite of the log looks at in one poll; `None` for the
    /// plan's own.
    pub(crate) log_scan: Option<u32>,
    pub(crate) save: bool,
    pub(crate) token_base: u64,
}

impl StoreSizes {
    /// A memory tier of `memory` chunks, and `paths` objects known at
    /// once. Blocks of [`BLOCK_DEFAULT`] bytes, keys of up to [`KEY_MOST`]
    /// bytes, no disk tier.
    #[must_use]
    pub const fn new(memory: u32, paths: u32) -> StoreSizes {
        StoreSizes {
            memory,
            paths,
            key_max: KEY_MOST,
            heads_max: HEADERS_DEFAULT,
            heads_set: false,
            block: BLOCK_DEFAULT,
            seed: 0,
            disk: 0,
            drives: 1,
            reads: DISK_READS_DEFAULT,
            writes: DISK_WRITES_DEFAULT,
            log: false,
            log_most: None,
            log_scan: None,
            save: false,
            token_base: 0,
        }
    }

    /// A disk tier of `chunks` chunks over `drives` cache files, one a
    /// drive: chunk `c` is place `c / drives` of file `c % drives`, so
    /// that blocks demoted together are read from every drive at once.
    #[must_use]
    pub const fn with_disk(mut self, chunks: u32, drives: u32) -> StoreSizes {
        (self.disk, self.drives) = (chunks, drives);
        self
    }

    /// Reads of the disk tier in flight at once, and writes to it: what
    /// the tier asks of its drives at most.
    #[must_use]
    pub const fn with_disk_ops(mut self, reads: u32, writes: u32) -> StoreSizes {
        (self.reads, self.writes) = (reads, writes);
        self
    }

    /// Keep a log of the disk tier, so that a store built on the same
    /// files after the process ended, in the same boot, finds the blocks
    /// this one wrote. The log is a file of its own, appended and never
    /// synced, and three more chunks of the memory tier's class, which
    /// the plan adds.
    #[must_use]
    pub const fn with_log(mut self) -> StoreSizes {
        self.log = true;
        self
    }

    /// The length in bytes past which the log is rewritten while the
    /// store runs: a new one that holds only what the disk tier keeps
    /// takes its place, and the next is due when that one has grown to
    /// twice its length, and past this. 0 for a log that is never
    /// rewritten. Unset, it is sixteen blocks.
    #[must_use]
    pub const fn with_log_most(mut self, bytes: u64) -> StoreSizes {
        self.log_most = Some(bytes);
        self
    }

    /// The chunks of the disk tier a rewrite of the log says in one poll
    /// what they keep, at least one: what bounds the work a poll does
    /// for it. A rewrite of a tier that keeps more takes that many polls
    /// more, and nothing waits for it meanwhile. Unset, it is 256.
    #[must_use]
    pub const fn with_log_scan(mut self, chunks: u32) -> StoreSizes {
        self.log_scan = Some(chunks);
        self
    }

    /// Keep room on disk for the memory tier, so that a planned stop can
    /// write all of it there and the next start has it back: the store
    /// then caches no more blocks, in both tiers together, than the disk
    /// tier has chunks, and gives up a block on disk for one that comes
    /// when it would. For a disk tier that keeps a log and has at least
    /// as many chunks as the memory tier.
    #[must_use]
    pub const fn with_save(mut self) -> StoreSizes {
        self.save = true;
        self
    }

    /// The first backend token of the disk tier's files; they take
    /// [`StoreConfig::tokens`] from there. A store with no disk tier uses
    /// none.
    #[must_use]
    pub const fn with_token_base(mut self, base: u64) -> StoreSizes {
        self.token_base = base;
        self
    }

    /// The bytes of a block, and so of a chunk: a power of two from
    /// [`BLOCK_MIN`] to [`BLOCK_MOST`].
    #[must_use]
    pub const fn with_block(mut self, block: u32) -> StoreSizes {
        self.block = block;
        self
    }

    /// The longest key kept, from 1 to [`KEY_MOST`] bytes. The store sets
    /// that many bytes aside for each of its paths; an object with a
    /// longer key is not cached.
    #[must_use]
    pub const fn with_key_max(mut self, key_max: u32) -> StoreSizes {
        self.key_max = key_max;
        self
    }

    /// The bytes of the header lines that describe an object (its
    /// content type, its metadata, its modification time, and every other
    /// header of the origin's answer but those of the transport), kept
    /// for each path as they go on the wire, `name: value\r\n` a line,
    /// up to [`HEADERS_MOST`]. The store sets that many bytes aside for
    /// each of its paths; an object whose lines do not fit is not cached,
    /// and its reads are relayed. A cache's answer buffers must hold
    /// them beside the fields of their own (`HEAD_MIN`): a cache planned
    /// with buffers that cannot is refused. Unset, it is
    /// [`HEADERS_DEFAULT`], or, in a cache, as many as its answer buffers
    /// hold beside their own fields if that is fewer.
    #[must_use]
    pub const fn with_headers_max(mut self, bytes: u32) -> StoreSizes {
        (self.heads_max, self.heads_set) = (bytes, true);
        self
    }

    /// What the store's tables hash with, so that the keys that fall
    /// together in one store do not in another.
    #[must_use]
    pub const fn with_seed(mut self, seed: u64) -> StoreSizes {
        self.seed = seed;
        self
    }
}

/// A store's share of the backend: what [`StoreConfig::plan`] added.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StoreConfig {
    pub(crate) sizes: StoreSizes,
    /// Position of the first memory chunk in the block-aligned class.
    pub(crate) aligned_base: u32,
    /// The disk tier's set of files, when there is a disk tier.
    pub(crate) files: Option<FileConfig>,
    /// What direct I/O wants a length to be a multiple of.
    pub(crate) direct: u32,
}

/// The files of a disk tier of `s`, planned into `limits`: one a drive,
/// with an operation slot for every read and write in flight. A log adds
/// three files, the one taken back or in use, the one written, and the
/// directory they lie in, which a start, a rewrite and a planned stop
/// sync, one at a time; three operations, for an append to each of the
/// two and the rename, or the directory's; and one path, to rename it.
fn plan_disk(limits: Limits, s: &StoreSizes) -> Result<(Limits, FileConfig), ConfigError> {
    if s.drives == 0 || s.drives > s.disk || s.reads == 0 || s.writes == 0 {
        return Err(ConfigError::Disk);
    }
    let logs = u32::from(s.log);
    let more = |n: u32, by: u32| n.checked_add(by).ok_or(ConfigError::Tokens);
    let ops = more(more(s.reads, s.writes)?, 3 * logs)?;
    let sizes = FileSizes::new(more(s.drives, 3 * logs)?, ops)
        .with_shared(ops)
        .with_paths(logs)
        .with_sequence_max(1)
        .with_spans_max(1)
        .with_token_base(s.token_base);
    FileConfig::plan(limits, sizes).map_err(|why| match why {
        longshore_file::ConfigError::ClassSize => ConfigError::ClassSize,
        longshore_file::ConfigError::Tokens => ConfigError::Tokens,
        longshore_file::ConfigError::Ops
        | longshore_file::ConfigError::Sequence
        | longshore_file::ConfigError::Spans => ConfigError::Disk,
    })
}

impl StoreConfig {
    /// `limits` with room for a store of `sizes`, and the store's share.
    ///
    /// The memory tier is `memory` buffers of the block-aligned class, of
    /// one block each: what a socket sends from and a direct write takes.
    /// The class has one size, so a backend whose class is taken at
    /// another size is refused. A disk tier adds a set of files of its
    /// own: a file slot a drive, and an operation for every read and
    /// write the tier has in flight at once.
    pub fn plan(limits: Limits, sizes: StoreSizes) -> Result<(Limits, StoreConfig), ConfigError> {
        let s = sizes;
        if s.memory == 0 {
            return Err(ConfigError::Zero);
        }
        let direct = limits.block_size().max(4096);
        if !s.block.is_power_of_two()
            || s.block < BLOCK_MIN
            || s.block > BLOCK_MOST
            || !s.block.is_multiple_of(direct)
        {
            return Err(ConfigError::Block);
        }
        if s.paths == 0 || s.key_max == 0 || s.key_max > KEY_MOST || s.heads_max > HEADERS_MOST {
            return Err(ConfigError::Paths);
        }
        if limits.aligned_buffers() != 0 && limits.aligned_buffer_size() != s.block {
            return Err(ConfigError::ClassSize);
        }
        if s.log && s.disk == 0 {
            return Err(ConfigError::Disk);
        }
        if s.save && (!s.log || s.disk < s.memory) {
            return Err(ConfigError::Save);
        }
        let own = if s.log { LOG_CHUNKS } else { 0 };
        let chunks = limits
            .aligned_buffers()
            .checked_add(s.memory)
            .and_then(|n| n.checked_add(own))
            .ok_or(ConfigError::ClassSize)?;
        let (with_files, files) = match s.disk {
            0 => (limits, None),
            _ => {
                let (planned, files) = plan_disk(limits, &s)?;
                (planned, Some(files))
            }
        };
        let out = with_files
            .with_block_size(direct)
            .with_aligned_buffer_size(s.block)
            .with_aligned_buffers(chunks);
        if !crate::config::buffers_fit(&out) {
            return Err(ConfigError::ClassSize);
        }
        let config = StoreConfig {
            sizes,
            aligned_base: limits.aligned_buffers(),
            files,
            direct,
        };
        Ok((out, config))
    }

    /// Chunks of the memory tier's class the store has: the memory tier's,
    /// and three more for a log. A chunk's number, as a policy hears it, is
    /// below this.
    #[must_use]
    pub const fn chunks(&self) -> u32 {
        self.sizes.memory + if self.sizes.log { LOG_CHUNKS } else { 0 }
    }

    /// Whether the disk tier keeps a log.
    #[must_use]
    pub const fn log(&self) -> bool {
        self.sizes.log
    }

    /// Chunks a rewrite of the log says in one poll what they keep.
    #[must_use]
    pub const fn log_scan(&self) -> u32 {
        match self.sizes.log_scan {
            Some(0) => 1,
            Some(chunks) => chunks,
            None => 256,
        }
    }

    /// The length in bytes past which the log is rewritten; 0 if it
    /// never is.
    #[must_use]
    pub const fn log_most(&self) -> u64 {
        match self.sizes.log_most {
            Some(bytes) => bytes,
            None => 16 * self.sizes.block as u64,
        }
    }

    /// Whether the store keeps room on disk for its memory tier.
    #[must_use]
    pub const fn save(&self) -> bool {
        self.sizes.save
    }

    /// Chunks of the disk tier; 0 when there is none.
    #[must_use]
    pub const fn disk(&self) -> u32 {
        self.sizes.disk
    }

    /// Cache files of the disk tier: one a drive.
    #[must_use]
    pub const fn drives(&self) -> u32 {
        self.sizes.drives
    }

    /// The first backend token of the disk tier's files.
    #[must_use]
    pub const fn token_base(&self) -> u64 {
        self.sizes.token_base
    }

    /// How many backend tokens the disk tier's files use, from
    /// [`StoreConfig::token_base`]; 0 with no disk tier.
    #[must_use]
    pub fn tokens(&self) -> u64 {
        self.files.map_or(0, |files| files.tokens())
    }

    /// Chunks of the memory tier.
    #[must_use]
    pub const fn memory(&self) -> u32 {
        self.sizes.memory
    }

    /// Bytes of the header lines kept for each path.
    #[must_use]
    pub const fn headers_max(&self) -> u32 {
        self.sizes.heads_max
    }

    /// Bytes of a block.
    #[must_use]
    pub const fn block(&self) -> u32 {
        self.sizes.block
    }

    /// The hold counts of the memory tier's chunks, every chunk free: the
    /// `Extents` every call of the store that names a chunk takes, on a
    /// backend built from `limits`. Allocates; make it once.
    #[must_use]
    pub fn extents(&self, limits: &Limits) -> Extents {
        Extents::new(limits.aligned(self.aligned_base), self.chunks())
    }
}
