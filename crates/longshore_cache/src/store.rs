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
//! A store does no I/O and allocates nothing after it is built. So far it
//! has a memory tier only.

mod blocks;
mod check;
mod clock;
mod key;
mod paths;
mod policy;
mod sizes;
mod span;

pub use clock::Clock;
pub use key::{Version, BLOCKS_MOST, VERSIONS_MOST};
pub use paths::ETAG_MOST;
pub use policy::{Fate, MemoryVictim, Placement};
pub use sizes::{StoreConfig, StoreSizes, BLOCK_DEFAULT, BLOCK_MIN, BLOCK_MOST, KEY_MOST};
pub use span::{block_count, block_len, pieces, Piece, Pieces};

use blocks::{Blocks, Place};
use key::block_key;
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::Limits;
use paths::Paths;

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
    /// memory.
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
}

/// What a store knows of an object.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Known<'a> {
    version: Version,
    etag: &'a [u8],
    size: u64,
    confirmed_ns: u64,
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
}

/// What each memory chunk holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Owner {
    /// The block's key; 0 for none.
    key: u64,
    /// The slot of the block's path.
    path: u32,
}

const NOBODY: Owner = Owner { key: 0, path: 0 };

/// The storage half of a cache. See the [module](self).
pub struct Store<P: Placement = Clock> {
    cfg: StoreConfig,
    /// The buffer of memory chunk 0.
    first: u32,
    paths: Paths,
    blocks: Blocks,
    owners: Box<[Owner]>,
    next_version: u64,
    policy: P,
    /// Where a policy names its victims.
    victims: [MemoryVictim; BATCH_MOST],
}

impl Store<Clock> {
    /// The store `config` plans, with the default policy, on a backend
    /// built from `limits`. Allocates everything the store will use.
    #[must_use]
    pub fn new(config: StoreConfig, limits: &Limits) -> Store<Clock> {
        Store::with_policy(config, limits, Clock::new(config.memory()))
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
            paths: Paths::new(s.paths, s.key_max, s.seed),
            blocks: Blocks::new(s.memory, s.seed),
            owners: vec![NOBODY; s.memory as usize].into_boxed_slice(),
            next_version: 1,
            policy,
            victims: [MemoryVictim::new(0, Fate::Drop); BATCH_MOST],
        }
    }

    /// What the store knows of `path`.
    #[must_use]
    pub fn known(&self, path: Path<'_>) -> Option<Known<'_>> {
        let slot = self.paths.get(self.paths.find(path.origin, path.key)?);
        Some(Known {
            version: Version(slot.version),
            etag: slot.etag(),
            size: slot.size,
            confirmed_ns: slot.confirmed_ns,
        })
    }

    /// The origin says `path` is `size` bytes at `etag`, at `now_ns`.
    ///
    /// A path the store knows at that ETag and size is confirmed, and
    /// keeps its version. At another, or new to the store, it gets a
    /// version no object ever had, and what was cached of the old one is
    /// dropped. A new path that finds every slot used takes that of a path
    /// with no block in memory.
    pub fn learn(
        &mut self,
        x: &mut Extents,
        path: Path<'_>,
        (etag, size): (&[u8], u64),
        now_ns: u64,
    ) -> Result<Version, StoreError> {
        if path.key.is_empty() || path.key.len() > self.cfg.sizes.key_max as usize {
            return Err(StoreError::Key);
        }
        if etag.is_empty() {
            return Err(StoreError::NoEtag);
        }
        if etag.len() > ETAG_MOST {
            return Err(StoreError::Etag);
        }
        if block_count(size, self.cfg.block()) > BLOCKS_MOST {
            return Err(StoreError::TooLarge);
        }
        let found = self.paths.find(path.origin, path.key);
        if let Some(slot) = found {
            let known = self.paths.get_mut(slot);
            if known.etag() == etag && known.size == size {
                known.confirmed_ns = now_ns;
                return Ok(Version(known.version));
            }
        }
        if self.next_version >= VERSIONS_MOST {
            return Err(StoreError::Versions);
        }
        let slot = match found {
            Some(slot) => {
                self.drop_blocks(x, slot);
                slot
            }
            None => self.new_path(x, path)?,
        };
        let version = self.next_version;
        self.next_version += 1;
        let known = self.paths.get_mut(slot);
        known.etag[..etag.len()].copy_from_slice(etag);
        known.etag_len = etag.len() as u8;
        (known.version, known.size, known.confirmed_ns) = (version, size, now_ns);
        Ok(Version(version))
    }

    /// A slot for `path`, which the store does not know: a free one, or
    /// that of a path with no block in memory, forgotten for it.
    fn new_path(&mut self, x: &mut Extents, path: Path<'_>) -> Result<u32, StoreError> {
        if let Some(slot) = self.paths.insert(path.origin, path.key) {
            return Ok(slot);
        }
        let victim = self.paths.victim().ok_or(StoreError::Full)?;
        self.drop_blocks(x, victim);
        self.paths.remove(victim);
        self.paths
            .insert(path.origin, path.key)
            .ok_or(StoreError::Full)
    }

    /// Forget `path` and drop what is cached of it. Whether it was known.
    pub fn forget(&mut self, x: &mut Extents, path: Path<'_>) -> bool {
        let Some(slot) = self.paths.find(path.origin, path.key) else {
            return false;
        };
        self.drop_blocks(x, slot);
        self.paths.remove(slot);
        true
    }

    /// Drop every cached block of the path in `slot`: a walk of its block
    /// numbers that ends at the last one cached, so an object with nothing
    /// cached costs nothing.
    fn drop_blocks(&mut self, x: &mut Extents, slot: u32) {
        let known = *self.paths.get(slot);
        let count = block_count(known.size, self.cfg.block());
        for n in 0..count {
            if self.paths.get(slot).blocks == 0 {
                break;
            }
            let key = block_key(Version(known.version), n as u32);
            if let Some(Place::Memory(chunk)) = self.blocks.get(key) {
                self.evict(x, chunk);
            }
        }
    }

    /// The memory chunk that holds block `block` of `version`, held once
    /// more for the caller, who releases it with [`Store::release`] when
    /// done; `None` if the block is not cached. A read: the policy hears
    /// of it.
    pub fn find(&mut self, x: &mut Extents, version: Version, block: u32) -> Option<Extent> {
        if u64::from(block) >= BLOCKS_MOST {
            return None;
        }
        let Place::Memory(chunk) = self.blocks.get(block_key(version, block))?;
        x.hold(chunk).ok()?;
        self.policy.on_memory_hit(chunk.buf().get() - self.first);
        Some(chunk)
    }

    /// A free memory chunk to fetch a block into, held for the caller.
    /// When the tier is full a batch of the policy's victims is evicted
    /// first; `None` if that frees none, as when every victim is being
    /// read: the block is then served without being cached.
    pub fn take(&mut self, x: &mut Extents) -> Option<Extent> {
        if let Some(chunk) = x.take() {
            return Some(chunk);
        }
        // Up to eight, and never more than a sixteenth of the tier, so
        // that a small tier is not emptied for one block.
        let batch = (self.owners.len() / 16).clamp(1, BATCH_MOST);
        let named = self.policy.memory_victims(&mut self.victims[..batch]);
        for k in 0..named.min(batch) {
            let chunk = self.victims[k].chunk() as usize;
            let held = self.owners.get(chunk).map_or(0, |o| o.key);
            if let Some(Place::Memory(extent)) = self.blocks.get(held).filter(|_| held != 0) {
                self.evict(x, extent);
            }
        }
        x.take()
    }

    /// The block `block` of `version` of `path` was fetched whole into
    /// `chunk`, which the caller holds: keep it. The store takes a hold of
    /// its own; the caller's stays the caller's.
    ///
    /// Refused, and nothing kept, if the path is no longer at that
    /// version, the version has no such block, the block is cached
    /// already, or the chunk is not a live chunk of the tier.
    pub fn insert(
        &mut self,
        x: &mut Extents,
        path: Path<'_>,
        (version, block): (Version, u32),
        chunk: Extent,
    ) -> Result<(), StoreError> {
        let slot = self
            .paths
            .find(path.origin, path.key)
            .filter(|slot| self.paths.get(*slot).version == version.0)
            .ok_or(StoreError::Stale)?;
        if u64::from(block) >= block_count(self.paths.get(slot).size, self.cfg.block()) {
            return Err(StoreError::NoSuchBlock);
        }
        let key = block_key(version, block);
        if self.blocks.get(key).is_some() {
            return Err(StoreError::Present);
        }
        let at = self.chunk_of(x, chunk).ok_or(StoreError::Chunk)?;
        if self.owners[at].key != 0 || x.hold(chunk).is_err() {
            return Err(StoreError::Chunk);
        }
        let _: bool = self.blocks.insert(key, Place::Memory(chunk));
        self.owners[at] = Owner { key, path: slot };
        let known = self.paths.get_mut(slot);
        (known.blocks, known.in_memory) = (known.blocks + 1, known.in_memory + 1);
        self.policy.on_memory_admit(at as u32);
        Ok(())
    }

    /// Let go of a hold [`Store::find`] or [`Store::take`] gave. Whether
    /// the chunk is free again.
    pub fn release(&mut self, x: &mut Extents, chunk: Extent) -> bool {
        x.release(chunk).unwrap_or(false)
    }

    /// The number of the live chunk `chunk` in the memory tier.
    fn chunk_of(&self, x: &Extents, chunk: Extent) -> Option<usize> {
        let at = chunk.buf().get().checked_sub(self.first)? as usize;
        (at < self.owners.len() && x.is_live(chunk)).then_some(at)
    }

    /// Take the block out of memory chunk `chunk`, which holds one, and
    /// let go of the store's hold: the chunk is free once its readers are
    /// done.
    fn evict(&mut self, x: &mut Extents, chunk: Extent) {
        let at = (chunk.buf().get() - self.first) as usize;
        let owner = core::mem::replace(&mut self.owners[at], NOBODY);
        let _: Option<Place> = self.blocks.remove(owner.key);
        let known = self.paths.get_mut(owner.path);
        (known.blocks, known.in_memory) = (known.blocks - 1, known.in_memory - 1);
        self.policy.on_memory_leave(at as u32);
        let _: bool = self.release(x, chunk);
    }

    /// Blocks in the memory tier.
    #[must_use]
    pub const fn memory_blocks(&self) -> usize {
        self.blocks.len()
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
