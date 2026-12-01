// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The memory tier: blocks found, chunks taken for a fill, blocks kept,
//! and a batch evicted when the tier is full.

use super::blocks::Place;
use super::key::block_key;
use super::tier::DiskState;
use super::{
    block_count, Fate, Moving, Owner, Path, Placement, Store, StoreError, Version, BATCH_MOST,
    BLOCKS_MOST, NOBODY,
};
use longshore_common::io::extents::{Extent, Extents};

impl<P: Placement> Store<P> {
    /// The memory chunk that holds block `block` of `version`, held once
    /// more for the caller, who releases it with [`Store::release`] when
    /// done; `None` if the block is not cached. A read: the policy hears
    /// of it.
    pub fn find(&mut self, x: &mut Extents, version: Version, block: u32) -> Option<Extent> {
        if u64::from(block) >= BLOCKS_MOST {
            return None;
        }
        let Some(Place::Memory(chunk)) = self.blocks.get(block_key(version, block)) else {
            return None;
        };
        x.hold(chunk).ok()?;
        self.policy.on_memory_hit(chunk.buf().get() - self.first);
        self.counts.memory_hits += 1;
        Some(chunk)
    }

    /// A free memory chunk to fetch a block into, held for the caller.
    /// When the tier is full a batch of the policy's victims is evicted
    /// first; `None` if that frees none, as when every victim is being
    /// read or written to disk. A victim's chunk frees when its write
    /// ends: the cache's request that wanted one waits and asks again at
    /// its next poll, within the answer's bound.
    pub fn take(&mut self, x: &mut Extents) -> Option<Extent> {
        let got = x.take();
        if got.is_none() || self.runs_low(x) {
            self.evict_batch(x);
        }
        let chunk = got.or_else(|| x.take());
        if chunk.is_none() {
            self.counts.uncached += 1;
        }
        chunk
    }

    /// The most victims one eviction takes: up to eight, and never more
    /// than a sixteenth of the tier, so that a small tier is not emptied
    /// for one block.
    fn batch(&self) -> usize {
        (self.owners.len() / 16).clamp(1, BATCH_MOST)
    }

    /// Whether the chunks free and those a write to disk will free are
    /// fewer than a batch. A victim that goes to disk frees its chunk
    /// only when its write has ended, so a store with a disk tier evicts
    /// a batch ahead of the fill that would find nothing free.
    fn runs_low(&self, x: &Extents) -> bool {
        let Some(tier) = &self.tier else {
            return false;
        };
        tier.state == DiskState::Ready && x.free_count() + tier.moving() < self.batch()
    }

    /// Evict a batch of the policy's victims: each dropped, or on its way
    /// to disk.
    fn evict_batch(&mut self, x: &mut Extents) {
        let batch = self.batch();
        let named = self.policy.memory_victims(&mut self.victims[..batch]);
        for k in 0..named.min(batch) {
            let victim = self.victims[k];
            let at = victim.chunk() as usize;
            let held = self.owners.get(at).map_or(0, |o| o.key);
            let Some(Place::Memory(extent)) = self.blocks.get(held).filter(|_| held != 0) else {
                continue;
            };
            if victim.fate() == Fate::Demote && self.queue(at, held) {
                continue;
            }
            self.evict(x, extent);
            self.counts.dropped += 1;
        }
    }

    /// The block `block` of `version` of `path` was fetched whole into
    /// `chunk`, which the caller holds: keep it. The store takes a hold of
    /// its own; the caller's stays the caller's.
    ///
    /// Refused, and nothing kept, if the path is no longer at that
    /// version, the version has no such block, the block is cached
    /// already, or the chunk is not a live chunk of the tier that holds
    /// no block and that the disk tier is neither reading into nor still
    /// writing from; or, in a store that keeps room on disk for its
    /// memory tier, if there is none for one block more.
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
        if self.owners[at].key != 0 || self.flying(chunk) {
            return Err(StoreError::Chunk);
        }
        if self.stopped() {
            return Err(StoreError::Stopping);
        }
        if !self.room() {
            return Err(StoreError::Full);
        }
        if x.hold(chunk).is_err() {
            return Err(StoreError::Chunk);
        }
        let _: bool = self.blocks.insert(key, Place::Memory(chunk));
        self.owners[at] = Owner {
            key,
            path: slot,
            moving: Moving::No,
            rank: 0,
        };
        self.in_memory += 1;
        let known = self.paths.get_mut(slot);
        (known.blocks, known.in_memory) = (known.blocks + 1, known.in_memory + 1);
        self.policy.on_memory_admit(at as u32);
        self.counts.kept += 1;
        Ok(())
    }

    /// Whether the disk tier's files are reading into `chunk`, or writing
    /// from it: its bytes are not the caller's to say until they are done.
    fn flying(&self, chunk: Extent) -> bool {
        let mut flying = self.tier.iter().flat_map(|tier| tier.flying());
        flying.any(|other| other.buf() == chunk.buf())
    }

    /// Let go of a hold [`Store::find`] or [`Store::take`] gave. Whether
    /// the chunk is free again.
    pub fn release(&mut self, x: &mut Extents, chunk: Extent) -> bool {
        x.release(chunk).unwrap_or(false)
    }

    /// The number of the live chunk `chunk` in the memory tier.
    pub(super) fn chunk_of(&self, x: &Extents, chunk: Extent) -> Option<usize> {
        let at = chunk.buf().get().checked_sub(self.first)? as usize;
        (at < self.owners.len() && x.is_live(chunk)).then_some(at)
    }

    /// Take the block out of memory chunk `chunk`, which holds one, and
    /// let go of the store's hold: the chunk is free once its readers are
    /// done.
    pub(super) fn evict(&mut self, x: &mut Extents, chunk: Extent) {
        let at = (chunk.buf().get() - self.first) as usize;
        let owner = core::mem::replace(&mut self.owners[at], NOBODY);
        let _: Option<Place> = self.blocks.remove(owner.key);
        self.in_memory -= 1;
        let known = self.paths.get_mut(owner.path);
        (known.blocks, known.in_memory) = (known.blocks - 1, known.in_memory - 1);
        self.policy.on_memory_leave(at as u32);
        let _: bool = self.release(x, chunk);
    }
}
