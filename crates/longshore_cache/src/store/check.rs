// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The store's check at rest: whether its index and its tiers agree.

use super::blocks::Place;
use super::disk::Use;
use super::key::BLOCK_BITS;
use super::logfile::Stop;
use super::tier::{DiskState, Job};
use super::{block_count, Placement, Store};
use crate::Broken;
use longshore_common::io::extents::{Extent, Extents};

pub(crate) const ENTRY: &str = "a block's entry names a chunk that is not its own";
pub(crate) const OWNER: &str = "a chunk holds a block the index does not name";
pub(crate) const HOLD: &str = "a chunk that holds a block is not held";
pub(crate) const PATH: &str = "a block is of no path the store knows, or of an old version";
pub(crate) const COUNTS: &str = "a path's counts are not those of its blocks";
pub(crate) const VERSION: &str = "two paths share a version, or one is not yet named";
pub(crate) const FREE: &str = "the tier's free chunks are not those that hold nothing";
pub(crate) const DISK: &str =
    "a disk chunk is not what the index and the tier's reads and writes say";
pub(crate) const DISK_FREE: &str = "the disk tier's free chunks are not those that hold nothing";
pub(crate) const RESERVE: &str = "more blocks are cached than the disk tier could hold at a stop";
pub(crate) const STOP: &str =
    "a planned stop syncs while a block is on its way to disk or the log is still owed";
pub(crate) const REWRITE: &str =
    "a log being written names a chunk the log in use does not, or the two are counted apart wrongly";

impl<P: Placement> Store<P> {
    /// Whether the store's books agree, with `x` the hold counts of its
    /// memory tier and `held` every chunk someone else holds at this
    /// moment, to fetch into or to read: every block's entry names the
    /// chunk that holds it, in memory or on disk, and every such memory
    /// chunk is held, every block is of a path the store knows at its
    /// current version, each path counts exactly its blocks, no version
    /// is shared, and no chunk of either tier has leaked: a memory chunk
    /// is free, holds a block, is one of `held` or is being read into or
    /// written from; a disk chunk is free, keeps a block, is being
    /// written, or waits for the read of a block it lost.
    pub fn audit(&self, x: &Extents, held: &[Extent]) -> Result<(), Broken> {
        match self.broken(x, held) {
            Some(what) => Err(Broken::new(what)),
            None => Ok(()),
        }
    }

    fn broken(&self, x: &Extents, held: &[Extent]) -> Option<&'static str> {
        let mut owned = 0;
        for (at, owner) in self.owners.iter().enumerate() {
            if owner.key == 0 {
                continue;
            }
            owned += 1;
            let Some(Place::Memory(chunk)) = self.blocks.get(owner.key) else {
                return Some(OWNER);
            };
            if (chunk.buf().get() - self.first) as usize != at {
                return Some(ENTRY);
            }
            if !x.is_live(chunk) {
                return Some(HOLD);
            }
            if !self.of_path(owner.key, owner.path) {
                return Some(PATH);
            }
        }
        if owned + self.on_disk(None) != self.blocks.len() {
            return Some(ENTRY);
        }
        if owned != self.in_memory {
            return Some(COUNTS);
        }
        if self.cfg.sizes.save && self.blocks.len() > self.cfg.sizes.disk as usize {
            return Some(RESERVE);
        }
        // Chunks that hold no block and are not free: each is held by
        // someone, once however many hold it, or by the files for a read
        // or a write in flight.
        let nobodys = |e: &Extent| {
            self.chunk_of(x, *e)
                .is_some_and(|at| self.owners[at].key == 0)
        };
        let of_held = |e: &Extent| held.iter().any(|other| other.buf() == e.buf());
        let first = |(k, e): &(usize, &Extent)| !of_held_before(held, *k, **e);
        let out = held
            .iter()
            .enumerate()
            .filter(first)
            .filter(|(_, e)| nobodys(e))
            .count();
        let flying = self.tier.iter().flat_map(|tier| tier.flying());
        let flying = flying.filter(|e| !of_held(e) && nobodys(e)).count();
        // And the chunks a log writes from are the store's own.
        let logs = self.tier.iter().filter_map(|tier| tier.log.as_ref());
        let own = logs
            .flat_map(|log| log.buffers.into_iter().chain([log.re.buffer]))
            .flatten()
            .count();
        if x.free_count() + owned + out + flying + own != self.owners.len() {
            return Some(FREE);
        }
        self.disk_broken().or_else(|| self.paths_broken())
    }

    /// Whether the block of `key` is one of the path in `slot` at its
    /// current version.
    fn of_path(&self, key: u64, slot: u32) -> bool {
        let path = self.paths.get(slot);
        let block = key & ((1 << BLOCK_BITS) - 1);
        path.used
            && path.version == key >> BLOCK_BITS
            && block < block_count(path.size, self.cfg.block())
    }

    /// Blocks the disk tier keeps: all of them, or those of the path in
    /// `slot`.
    fn on_disk(&self, slot: Option<u32>) -> usize {
        let chunks = self.tier.iter().flat_map(|tier| tier.disk.iter());
        chunks
            .filter(|(_, c)| c.state == Use::Kept && slot.is_none_or(|s| s == c.path))
            .count()
    }

    fn disk_broken(&self) -> Option<&'static str> {
        let tier = self.tier.as_ref()?;
        let (mut free, mut writing) = (0, 0);
        for (d, chunk) in tier.disk.iter() {
            match chunk.state {
                Use::Free => free += 1,
                Use::Writing => writing += 1,
                Use::Kept => {
                    if self.blocks.get(chunk.key) != Some(Place::Disk(d)) {
                        return Some(DISK);
                    }
                    if !self.of_path(chunk.key, chunk.path) {
                        return Some(PATH);
                    }
                }
                Use::Doomed => {
                    if chunk.reading.is_none() {
                        return Some(DISK);
                    }
                }
                Use::Dropped => {
                    if !chunk.queued && !chunk.freeing {
                        return Some(DISK);
                    }
                }
            }
        }
        // While a log is taken back the free chunks are not kept up: they
        // are found when the whole of it is applied.
        if tier.state != DiskState::Opening && free != tier.disk.free_len() {
            return Some(DISK_FREE);
        }
        if writing != tier.writes as usize {
            return Some(DISK);
        }
        // A planned stop syncs, and marks, what is all there: nothing is
        // being written, and the log has heard of everything.
        let syncing = |log: &super::logfile::Log| {
            !matches!(
                log.stop,
                Stop::No | Stop::Saving | Stop::Draining | Stop::Done | Stop::Failed
            )
        };
        let moving = tier.moving() != 0 || tier.disk.due().is_some();
        if tier.log.as_ref().is_some_and(syncing) && moving {
            return Some(STOP);
        }
        // While a log is written beside the one in use, from a chunk of
        // its own, it names a chunk only if that one does, and the
        // chunks the cursor has passed that only the one in use names
        // are counted. Once every record goes to both they say the same
        // and nobody keeps count; and with no rewrite under way the
        // cursor is at the start.
        let passed = || tier.disk.iter().take(tier.disk.passed() as usize);
        let apart = passed().filter(|(_, c)| c.logged && !c.based && !c.freeing);
        let ahead = passed().any(|(_, c)| c.based && !c.logged);
        let beside = tier.log.as_ref().is_some_and(|log| log.re.mirrors());
        let both = tier.log.as_ref().is_some_and(|log| log.re.both());
        // And one record of its own is appended at a time: the other
        // half of its chunk is the one being filled.
        let own = tier.jobs.iter().filter(|job| **job == Job::Rebase);
        if (beside && (ahead || apart.count() != tier.disk.unbased() as usize))
            || (!beside && !both && tier.disk.passed() != 0)
            || own.count() > 1
        {
            return Some(REWRITE);
        }
        None
    }

    fn paths_broken(&self) -> Option<&'static str> {
        for (slot, path) in self.paths.iter() {
            let mine = |o: &&super::Owner| o.key != 0 && o.path == slot;
            let in_memory = self.owners.iter().filter(mine).count();
            let blocks = in_memory + self.on_disk(Some(slot));
            if path.blocks as usize != blocks || path.in_memory as usize != in_memory {
                return Some(COUNTS);
            }
            let shared = |(other, p): (u32, &super::paths::PathSlot)| {
                other != slot && p.version == path.version
            };
            if path.version == 0
                || path.version >= self.next_version
                || self.paths.iter().any(shared)
            {
                return Some(VERSION);
            }
        }
        None
    }
}

/// Whether `held` names the chunk of `held[k]` before `k`.
fn of_held_before(held: &[Extent], k: usize, e: Extent) -> bool {
    held[..k].iter().any(|other| other.buf() == e.buf())
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "check_disk_tests.rs"]
mod disk_tests;
