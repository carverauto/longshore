// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Taking a log back: each entry applied to a store that holds nothing,
//! and every field of it checked. An entry that says what cannot be so
//! ends the whole of it: a store that starts cold fetches again, and one
//! that believes a wrong log serves wrong bytes.

use super::blocks::Place;
use super::disk::DiskChunk;
use super::format::Entry;
use super::key::block_key;
use super::paths::ETAG_MOST;
use super::{block_count, block_len, Placement, Store, Version, BLOCKS_MOST, VERSIONS_MOST};

impl<P: Placement> Store<P> {
    /// Forget everything: no path, no block, every disk chunk free. A
    /// store that could not take its log back starts from here.
    pub(super) fn forget_all(&mut self) {
        self.paths.clear();
        self.blocks.clear();
        self.next_version = 1;
        if let Some(tier) = self.tier.as_mut() {
            tier.disk.clear();
            (tier.saved, tier.restored) = (0, 0);
            if let Some(log) = tier.log.as_mut() {
                (log.marked, log.retracted) = (false, false);
            }
        }
    }

    /// Apply the entries of one record of a log. `false` if one of them
    /// is no entry, or says what cannot be so.
    pub(super) fn replay(&mut self, mut entries: &[u8]) -> bool {
        let whole = entries.len();
        while !entries.is_empty() {
            // The mark of a planned stop ends a log, and so does what a
            // start of this boot wrote over it: nothing follows.
            let ended = self.tier.as_ref().and_then(|tier| tier.log.as_ref());
            if ended.is_some_and(|log| log.marked || log.retracted) {
                return false;
            }
            let Some((entry, rest)) = Entry::get(entries) else {
                return false;
            };
            let applied = match entry {
                Entry::Path {
                    slot,
                    size,
                    origin,
                    etag,
                    key,
                    heads,
                } => self.replay_path(slot, (origin, key), (etag, size), heads),
                Entry::Add {
                    slot,
                    block,
                    chunk,
                    len,
                    crc,
                } => self.replay_add(slot, block, (chunk, len, crc), 0),
                Entry::Saved {
                    slot,
                    block,
                    chunk,
                    len,
                    crc,
                    rank,
                } => rank != 0 && self.replay_add(slot, block, (chunk, len, crc), rank),
                Entry::Free { chunk } => self.replay_free(chunk),
                // A stop writes its mark as a record of its own: that is
                // where the start that takes it back writes over it.
                Entry::Mark => {
                    let alone = entries.len() == whole && rest.is_empty();
                    let log = self.tier.as_mut().and_then(|tier| tier.log.as_mut());
                    alone
                        && log.is_some_and(|log| {
                            log.marked = true;
                            true
                        })
                }
                // Written over a mark, and so a record of its own. By a
                // start of another boot it says nothing: chunks may have
                // been written since.
                Entry::Retracted { boot } => {
                    let alone = entries.len() == whole && rest.is_empty();
                    let log = self.tier.as_mut().and_then(|tier| tier.log.as_mut());
                    alone
                        && log.is_some_and(|log| {
                            log.retracted = boot == log.boot;
                            true
                        })
                }
                Entry::Saving => self.tier.as_mut().is_some_and(|tier| {
                    tier.disk.unrank();
                    tier.saved = 0;
                    true
                }),
            };
            if !applied {
                return false;
            }
            entries = rest;
        }
        true
    }

    /// Path slot `slot` is of the object of `origin` and `key`, `size`
    /// bytes at `etag`. The object it was of before, if any, has no block
    /// left: the log freed each before it named the slot again. Nor has
    /// the object, if it was in another slot. The object gets a version
    /// of this store's own.
    fn replay_path(
        &mut self,
        slot: u32,
        (origin, key): (u16, &[u8]),
        (etag, size): (&[u8], u64),
        heads: Option<&[u8]>,
    ) -> bool {
        let fits = !key.is_empty()
            && !etag.is_empty()
            && etag.len() <= ETAG_MOST
            && block_count(size, self.cfg.block()) <= BLOCKS_MOST
            && self.next_version < VERSIONS_MOST;
        // A slot named again: every block of what it was of is freed.
        let left = self.paths.used(slot).map(|old| old.blocks);
        if !fits || left.is_some_and(|blocks| blocks != 0) {
            return false;
        }
        if left.is_some() {
            let _: bool = self.paths.unput(slot);
        }
        // An object that went and came again may have come into another
        // slot: the one it was in holds none of its blocks any more.
        if let Some(was) = self.paths.find(origin, key) {
            if self.paths.get(was).blocks != 0 {
                return false;
            }
            let _: bool = self.paths.unput(was);
        }
        if !self.paths.put(slot, origin, key) {
            return false;
        }
        let known = self.paths.get_mut(slot);
        known.etag[..etag.len()].copy_from_slice(etag);
        known.etag_len = etag.len() as u8;
        (known.version, known.size) = (self.next_version, size);
        self.next_version += 1;
        // Lines that do not fit this run's room leave the object to be
        // described by the origin at its first read, as before a log.
        if let Some(heads) = heads {
            let _: bool = self.paths.describe(slot, crate::heads::lines(heads));
        }
        true
    }

    /// Block `block` of the object in path slot `slot` is in disk chunk
    /// `chunk`, which is free: its first `len` bytes, and `len` is what
    /// a block of that number of that object is written with. `rank` is
    /// its place among the blocks a planned stop saved, 0 for a block it
    /// did not.
    fn replay_add(
        &mut self,
        slot: u32,
        block: u32,
        (chunk, len, crc): (u32, u32, u32),
        rank: u32,
    ) -> bool {
        let Some(path) = self.paths.used(slot).copied() else {
            return false;
        };
        let whole = block_len(path.size, self.cfg.block(), u64::from(block));
        if whole == 0 || len != whole.next_multiple_of(self.cfg.direct) {
            return false;
        }
        let key = block_key(Version(path.version), block);
        let Some(tier) = self.tier.as_mut() else {
            return false;
        };
        // A store that brings no saved block back, or has a smaller
        // memory tier than the one that saved, takes the block as any
        // other on disk.
        let rank = rank
            .checked_sub(1)
            .filter(|place| (*place as usize) < tier.by_rank.len())
            .map_or(0, |_| rank);
        if self.blocks.get(key).is_some()
            || !tier.disk.restore(
                chunk,
                DiskChunk {
                    rank,
                    ..DiskChunk::block(key, slot, (len, crc))
                },
            )
        {
            return false;
        }
        let _: bool = self.blocks.insert(key, Place::Disk(chunk));
        self.paths.get_mut(slot).blocks += 1;
        // Where the blocks a stop saved are, by their place in its
        // order: what the start brings back, first to last.
        if let Some(place) = rank.checked_sub(1) {
            tier.by_rank[place as usize] = chunk;
            tier.saved = tier.saved.max(rank);
        }
        true
    }

    /// Disk chunk `chunk`, which keeps a block, keeps none.
    fn replay_free(&mut self, chunk: u32) -> bool {
        let Some(tier) = self.tier.as_mut() else {
            return false;
        };
        let Some(was) = tier.disk.get(chunk).copied() else {
            return false;
        };
        if !tier.disk.forget(chunk) {
            return false;
        }
        let _: Option<Place> = self.blocks.remove(was.key);
        self.paths.get_mut(was.path).blocks -= 1;
        true
    }

    /// The log is taken back: paths that have no block left are
    /// forgotten, the free slots and chunks are found, and every chunk
    /// that keeps a block owes the new log that.
    pub(super) fn replayed(&mut self) {
        for slot in 0..self.cfg.sizes.paths {
            if self.paths.used(slot).is_some_and(|path| path.blocks == 0) {
                let _: bool = self.paths.unput(slot);
            }
        }
        self.paths.restack();
        if let Some(tier) = self.tier.as_mut() {
            tier.disk.restored();
        }
        self.counts.restored += self.disk_blocks() as u64;
    }
}

#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "replay_stop_tests.rs"]
mod stop_tests;
