// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Demotion: a memory victim the policy sends to disk is written there
//! from its chunk, off the path of any request, and is the disk tier's
//! when its write has ended well.

use super::blocks::Place;
use super::disk::{DiskChunk, Use};
use super::tier::DiskState;
use super::{block_len, Moving, Placement, Store, BATCH_MOST, BLOCKS_MOST, NOBODY};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::Io;

impl<P: Placement> Store<P> {
    /// Whether the block of `key` in memory chunk `at`, a victim, is on
    /// its way to disk: it was already, or it waits from here for the
    /// next poll to start its write. `false` when there is no disk tier
    /// ready, or as many victims are on their way as the tier writes at
    /// once: the victim is then dropped, and no fill waits for a drive.
    pub(super) fn queue(&mut self, at: usize, key: u64) -> bool {
        if self.owners[at].moving != Moving::No {
            return true;
        }
        let Some(tier) = self.tier.as_mut() else {
            return false;
        };
        if tier.state != DiskState::Ready || tier.moving() >= tier.writes_most as usize {
            return false;
        }
        let _: bool = tier.wanted.push(key);
        self.owners[at].moving = Moving::Queued;
        true
    }

    /// Start the write of every victim that waits for one.
    pub(super) fn start_demotions<IO: Io>(&mut self, io: &mut IO, x: &mut Extents) {
        while let Some(key) = self.tier.as_mut().and_then(|tier| tier.wanted.pop()) {
            // Still there, and still waiting: not evicted since, by a
            // policy that dropped it after all or because its object
            // changed.
            let Some(Place::Memory(chunk)) = self.blocks.get(key) else {
                continue;
            };
            let at = (chunk.buf().get() - self.first) as usize;
            if self.owners[at].moving != Moving::Queued {
                continue;
            }
            if self.write(io, x, (at, chunk, key)) {
                self.owners[at].moving = Moving::Writing;
            } else {
                self.evict(x, chunk);
                self.counts.dropped += 1;
            }
        }
    }

    /// Start the write of the block of `key`, in memory chunk `chunk` of
    /// number `at`, into a disk chunk. Whether it started.
    fn write<IO: Io>(
        &mut self,
        io: &mut IO,
        x: &mut Extents,
        (at, chunk, key): (usize, Extent, u64),
    ) -> bool {
        let path = self.owners[at].path;
        let size = self.paths.get(path).size;
        // The block's bytes and what fills its last sector: the chunk is
        // not written whole for a block that is not.
        let len = block_len(size, self.cfg.block(), key & (BLOCKS_MOST - 1))
            .next_multiple_of(self.cfg.direct);
        let crc = longshore_crc::crc32c(&io.buf(chunk.buf())[..len as usize]);
        let block = DiskChunk {
            rank: self.owners[at].rank,
            ..DiskChunk::block(key, path, (len, crc))
        };
        let Some(d) = self.disk_chunk(block) else {
            return false;
        };
        let Some(tier) = self.tier.as_mut() else {
            return false;
        };
        let started = tier.write(io, x, (d, chunk));
        if !started {
            tier.disk.give(d);
        }
        started
    }

    /// A free disk chunk for `block`; when the tier is full, a batch of
    /// the policy's victims is dropped first.
    fn disk_chunk(&mut self, block: DiskChunk) -> Option<u32> {
        let tier = self.tier.as_mut()?;
        if let Some(d) = tier.disk.take(block) {
            return Some(d);
        }
        self.drop_disk_victims();
        self.tier.as_mut()?.disk.take(block)
    }

    /// Drop the blocks of a batch of the policy's victims of the disk
    /// tier.
    fn drop_disk_victims(&mut self) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let batch = (tier.disk.len() / 16).clamp(1, BATCH_MOST);
        let named = self.policy.disk_victims(&mut tier.victims[..batch]);
        for k in 0..named.min(batch) {
            let d = self.tier.as_ref().map_or(0, |t| t.victims[k]);
            self.drop_disk_if_kept(d);
        }
    }

    /// Whether one more block may be cached.
    ///
    /// A store that saves its memory tier at a planned stop keeps, in
    /// both tiers together, no more blocks than the disk tier has chunks:
    /// then every block in memory has a chunk on disk to go to, and a
    /// stop never has to choose what to drop. When the next block would
    /// be one too many, a batch of the policy's victims on disk goes
    /// first; if it gives none up, the block is not cached.
    pub(super) fn room(&mut self) -> bool {
        let most = self.cfg.sizes.disk as usize;
        if !self.cfg.sizes.save || self.blocks.len() < most {
            return true;
        }
        self.drop_disk_victims();
        self.blocks.len() < most
    }

    fn drop_disk_if_kept(&mut self, d: u32) {
        let kept = |tier: &super::Tier| tier.disk.get(d).is_some_and(|c| c.state == Use::Kept);
        if self.tier.as_ref().is_some_and(kept) {
            self.drop_disk(d);
            self.counts.disk_dropped += 1;
        }
    }

    /// Drop the block disk chunk `d` keeps: no entry names it, and the
    /// chunk is free once no read of it is in flight.
    pub(super) fn drop_disk(&mut self, d: u32) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        let Some(chunk) = tier.disk.get(d).copied() else {
            return;
        };
        let _: Option<Place> = self.blocks.remove(chunk.key);
        self.paths.get_mut(chunk.path).blocks -= 1;
        self.policy.on_disk_leave(d);
        tier.disk.give(d);
    }

    /// The write of the block in memory chunk `chunk` into disk chunk `d`
    /// ended, well or not.
    ///
    /// Well, and the block still in that chunk: it is the disk tier's
    /// from here, and the memory chunk is free once its readers are done.
    /// Otherwise the disk chunk is free again, and a block whose write
    /// failed is dropped: nothing names bytes that may not be there.
    pub(super) fn wrote(&mut self, x: &mut Extents, (d, chunk): (u32, Extent), ok: bool) {
        let Some(tier) = self.tier.as_mut() else {
            return;
        };
        tier.writes -= 1;
        // The files held the chunk until now, so it took no other block:
        // it holds the one that was being written, or none, evicted
        // meanwhile.
        let at = (chunk.buf().get() - self.first) as usize;
        let mine = self.owners[at].moving == Moving::Writing;
        // A deliberate bug the explorations must find: a write that ends
        // is believed whatever became of its block meanwhile.
        #[cfg(longshore_mutant = "cache_stale_write_believed")]
        let mine = core::cmp::max(mine, ok);
        if !(ok && mine) {
            tier.disk.give(d);
            if mine {
                self.evict(x, chunk);
                self.counts.demote_failed += 1;
            }
            return;
        }
        tier.disk.keep(d);
        let owner = core::mem::replace(&mut self.owners[at], NOBODY);
        if owner.rank != 0 {
            self.counts.saved += 1;
        }
        let _: bool = self.blocks.put(owner.key, Place::Disk(d));
        self.paths.get_mut(owner.path).in_memory -= 1;
        self.in_memory -= 1;
        self.policy.on_memory_leave(at as u32);
        self.policy.on_disk_admit(d);
        self.counts.demoted += 1;
        let _: bool = self.release(x, chunk);
    }
}
