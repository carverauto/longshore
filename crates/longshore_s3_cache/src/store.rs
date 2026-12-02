// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The storage half of a cache: what it knows of each object, where each
//! cached block is, and which blocks stay.
//!
//! An object version is cached as blocks of one size, block `k` being its
//! bytes `[k * block, (k + 1) * block)`, each in one chunk of that size.
//! The memory tier's chunks are buffers of the backend's block-aligned
//! class: the buffer a block was fetched into is the buffer it is served
//! from. A chunk is held, through the caller's [`Extents`], by the store
//! while it keeps the block and by everyone who reads or writes it, and is
//! free again only when the last of them lets go.
//!
//! [`Extents`]: crate::io::extents::Extents
//!
//! A disk tier, when the store is planned with one, is a set of cache
//! files of its own, opened for direct I/O through `longshore_file`: a
//! memory victim the policy sends there is written from its chunk, and a
//! block read back is read into a chunk and checked against the CRC-32C
//! taken when it was written, so that no fault of a drive is served. A
//! block is in one tier, never both.
//!
//! A disk tier planned with a log says to it, as it runs, which chunk
//! holds which block; the next store on the same files, in the same boot,
//! takes the log back and has the tier as the last one left it. Nothing
//! is synced: after a reboot the tier starts cold.
//!
//! A store allocates nothing after it is built. Without a disk tier it
//! does no I/O; with one, only [`Store::open_disk`], [`Store::read`],
//! [`Store::on_completion`] and [`Store::poll`] do.
//!
//! ```text
//! store.open_disk(&mut io, &mut x, &files)  once: open the cache files
//! io.tick(wait, &mut out)                   collect
//! store.on_completion(&mut io, &mut x, c)   route: false means "not mine"
//! store.poll(&mut io, &mut x)               start the writes that wait
//! store.next_event()                        pull events until None
//! ```

mod blocks;
mod boot;
mod check;
mod chunk;
mod clock;
mod counts;
mod demote;
#[cfg(feature = "sim")]
mod digest;
mod disk;
mod drive;
mod fifo;
mod format;
mod handover;
pub(crate) mod key;
mod learn;
mod log;
mod logfile;
mod memory;
mod newlog;
mod passing;
mod paths;
mod policy;
mod promote;
mod record;
mod relog;
mod replay;
mod rewrite;
mod sizes;
mod span;
mod stop;
mod tell;
mod tier;

pub use clock::Clock;
pub use counts::StoreCounts;
pub use drive::StoreEvent;
pub use key::{Version, BLOCKS_MOST, VERSIONS_MOST};
pub use logfile::DiskFiles;
pub use paths::ETAG_MOST;
pub(crate) use paths::HEADS_UNKNOWN;
pub use policy::{Fate, MemoryVictim, Placement};
pub use sizes::{
    StoreConfig, StoreSizes, BLOCK_DEFAULT, BLOCK_MIN, BLOCK_MOST, DISK_READS_DEFAULT,
    DISK_WRITES_DEFAULT, HEADERS_DEFAULT, HEADERS_MOST, KEY_MOST,
};
pub use span::{block_count, block_len, pieces, Piece, Pieces};
pub use tier::DiskState;

use blocks::Blocks;
use longshore_common::io::Limits;
use paths::Paths;
use tier::Tier;

/// What a cache file of the disk tier failed with, from `longshore_file`.
pub use longshore_file::FileError;

/// The most victims one eviction takes.
const BATCH_MOST: usize = 8;

/// Why a store refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StoreError {
    /// The key is empty, or longer than the store keeps.
    Key,
    /// The origin gave no ETag: nothing would tell a new version of the
    /// object from the cached one.
    NoEtag,
    /// The ETag is longer than [`ETAG_MOST`].
    Etag,
    /// The object has more than [`BLOCKS_MOST`] blocks.
    TooLarge,
    /// Every path the store may know is known, and each has a block in
    /// memory; or a store that keeps room on disk for its memory tier has
    /// none for one block more.
    Full,
    /// The store has named [`VERSIONS_MOST`] versions.
    Versions,
    /// The path is not known, or is at another version: the object changed
    /// or was forgotten since the version was named.
    Stale,
    /// The version has no such block.
    NoSuchBlock,
    /// The block is cached already.
    Present,
    /// The chunk is not a live chunk of the memory tier.
    Chunk,
    /// The store has no disk tier, or its files were opened before.
    NoDisk,
    /// The cache files given are not one a drive, each its own, or one
    /// has a path the files cannot take.
    Drives,
    /// The block is not on disk: it is in memory, or not cached.
    NotOnDisk,
    /// As many reads of the disk tier are in flight as it was planned
    /// for.
    Busy,
    /// The store keeps a log of its disk tier and has not yet taken the
    /// old one back: it learns nothing until the tier is ready or off.
    NotReady,
    /// The store is ending a planned stop, or has ended it: what was in
    /// memory is written, and it takes no block more.
    Stopping,
}

/// An object, as a request names it: the origin it is of, by a number the
/// cache's program gives each, and its key there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Path<'a> {
    origin: u16,
    key: &'a [u8],
}

impl<'a> Path<'a> {
    /// The object at `key` of origin `origin`.
    #[must_use]
    pub const fn new(origin: u16, key: &'a [u8]) -> Path<'a> {
        Path { origin, key }
    }

    /// The number of its origin.
    #[must_use]
    pub const fn origin(&self) -> u16 {
        self.origin
    }

    /// Its key there.
    #[must_use]
    pub const fn key(&self) -> &'a [u8] {
        self.key
    }
}

/// What a store knows of an object.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Known<'a> {
    version: Version,
    etag: &'a [u8],
    size: u64,
    confirmed_ns: u64,
    headers: Option<&'a [u8]>,
}

impl<'a> Known<'a> {
    /// The version the store numbers it.
    #[must_use]
    pub const fn version(&self) -> Version {
        self.version
    }

    /// Its ETag, as the origin gave it.
    #[must_use]
    pub const fn etag(&self) -> &'a [u8] {
        self.etag
    }

    /// Its size in bytes.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// When the origin last said so, on the clock the store was given.
    #[must_use]
    pub const fn confirmed_ns(&self) -> u64 {
        self.confirmed_ns
    }

    /// The header lines that describe it, as the origin's last answer
    /// about it gave them ([`Store::describe`]): `name: value\r\n` each,
    /// in the order they came. `None` while they are not known: for a
    /// version learned from a write, a listing or a log, until the origin
    /// is asked about it, and for one whose lines did not fit.
    #[must_use]
    pub const fn headers(&self) -> Option<&'a [u8]> {
        self.headers
    }
}

/// What each memory chunk holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
struct Owner {
    /// The block's key; 0 for none.
    key: u64,
    /// The slot of the block's path.
    path: u32,
    /// Whether the block is on its way to disk.
    moving: Moving,
    /// For a block a planned stop is writing to disk: which it is of
    /// those the stop writes, from 1. 0 for any other.
    rank: u32,
}

/// How far a memory victim is on its way to disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
enum Moving {
    /// It is not going.
    No,
    /// It waits for the next [`Store::poll`] to start its write.
    Queued,
    /// Its write is in flight.
    Writing,
}

const NOBODY: Owner = Owner {
    key: 0,
    path: 0,
    moving: Moving::No,
    rank: 0,
};

/// The storage half of a cache. See the [module](self).
pub struct Store<P: Placement = Clock> {
    cfg: StoreConfig,
    /// The buffer of memory chunk 0.
    first: u32,
    paths: Paths,
    blocks: Blocks,
    owners: Box<[Owner]>,
    /// Blocks in the memory tier.
    in_memory: usize,
    next_version: u64,
    policy: P,
    /// Where a policy names its victims.
    victims: [MemoryVictim; BATCH_MOST],
    /// The disk tier, when the store was planned with one.
    tier: Option<Tier>,
    counts: StoreCounts,
}

impl Store<Clock> {
    /// The store `config` plans, with the default policy, on a backend
    /// built from `limits`. Allocates everything the store will use.
    #[must_use]
    pub fn new(config: StoreConfig, limits: &Limits) -> Store<Clock> {
        let policy = Clock::with_disk(config.chunks(), config.disk());
        Store::with_policy(config, limits, policy)
    }
}

impl<P: Placement> Store<P> {
    /// As [`Store::new`], with `policy` deciding which blocks stay.
    #[must_use]
    pub fn with_policy(config: StoreConfig, limits: &Limits, policy: P) -> Store<P> {
        let s = config.sizes;
        Store {
            cfg: config,
            first: limits.aligned(config.aligned_base).get(),
            paths: Paths::new(s.paths, (s.key_max, s.heads_max), s.seed),
            blocks: Blocks::new(config.chunks() as usize + s.disk as usize, s.seed),
            owners: vec![NOBODY; config.chunks() as usize].into_boxed_slice(),
            in_memory: 0,
            next_version: 1,
            policy,
            victims: [MemoryVictim::new(0, Fate::Drop); BATCH_MOST],
            tier: config.files.map(|files| Tier::new(&config, files, limits)),
            counts: StoreCounts::default(),
        }
    }

    /// The store's counts since it was built.
    #[must_use]
    pub const fn counts(&self) -> StoreCounts {
        self.counts
    }

    /// Blocks in the memory tier.
    #[must_use]
    pub const fn memory_blocks(&self) -> usize {
        self.in_memory
    }

    /// Blocks in the disk tier.
    #[must_use]
    pub const fn disk_blocks(&self) -> usize {
        self.blocks.len() - self.in_memory
    }

    /// Cache files of the disk tier that are open, or being opened or
    /// closed: one a drive once the tier is ready, none once a tier that
    /// is off has come to rest.
    #[must_use]
    pub fn disk_files(&self) -> u32 {
        let open = |tier: &Tier| tier.files.usage().files();
        self.tier.as_ref().map_or(0, open)
    }

    /// Bytes of the disk tier's log, as far as it is appended: 0 for a
    /// tier that keeps none, or has not started its own yet. The log
    /// grows while the store runs; past its bound it is rewritten, and
    /// the next start writes it anew.
    #[must_use]
    pub fn log_bytes(&self) -> u64 {
        let log = self.tier.as_ref().and_then(|tier| tier.log.as_ref());
        log.map_or(0, |log| log.off)
    }

    /// What the disk tier is doing.
    #[must_use]
    pub fn disk_state(&self) -> DiskState {
        self.tier
            .as_ref()
            .map_or(DiskState::None, |tier| tier.state)
    }

    /// Whether the disk tier's log is being rewritten: a new one, of
    /// what the tier keeps, is on its way into the place of one that
    /// has grown past its bound.
    #[must_use]
    pub fn log_rewriting(&self) -> bool {
        let log = self.tier.as_ref().and_then(|tier| tier.log.as_ref());
        log.is_some_and(|log| log.re.phase != relog::Phase::Idle)
    }

    /// Paths the store knows.
    #[must_use]
    pub fn paths(&self) -> usize {
        self.paths.len()
    }

    /// The policy, for a program that keeps something of its own in it.
    pub fn policy_mut(&mut self) -> &mut P {
        &mut self.policy
    }

    /// The store's share of the backend.
    #[must_use]
    pub const fn config(&self) -> StoreConfig {
        self.cfg
    }
}
