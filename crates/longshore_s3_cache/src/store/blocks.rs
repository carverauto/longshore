// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The block table: where each cached block is. A table of fixed capacity,
//! made once, with at most one entry a chunk.

use longshore_common::io::extents::Extent;

/// Where a cached block is. A block is in one tier, never both.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Place {
    /// In this chunk of the memory tier, held by the store.
    Memory(Extent),
    /// In the chunk of this number of the disk tier.
    Disk(u32),
}

/// No key: a block's key is never 0, its version being 1 at least.
const EMPTY: u64 = 0;

/// Block keys to places, by open addressing with linear probing. It holds
/// at most half its slots, so a probe ends at an empty one.
pub(crate) struct Blocks {
    pub(super) keys: Box<[u64]>,
    pub(super) places: Box<[Option<Place>]>,
    pub(super) mask: usize,
    /// The most blocks it holds: half its slots.
    pub(super) most: usize,
    pub(super) seed: u64,
    pub(super) len: usize,
}

impl Blocks {
    /// Room for `chunks` blocks: one a chunk.
    pub(crate) fn new(chunks: usize, seed: u64) -> Blocks {
        let slots = (chunks * 2).next_power_of_two().max(8);
        Blocks {
            keys: vec![EMPTY; slots].into_boxed_slice(),
            places: vec![None; slots].into_boxed_slice(),
            mask: slots - 1,
            most: slots / 2,
            seed,
            len: 0,
        }
    }

    /// Where the probe for `key` starts.
    fn home(&self, key: u64) -> usize {
        // A multiply and a fold mix every bit of the key into the low ones.
        let mixed = (key ^ self.seed).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (mixed ^ (mixed >> 32)) as usize & self.mask
    }

    /// The slot that holds `key`, or the empty one its probe ends at.
    fn slot(&self, key: u64) -> usize {
        let mut at = self.home(key);
        // One pass at most: whatever the table holds, a probe ends.
        for _ in 0..self.mask {
            if self.keys[at] == EMPTY || self.keys[at] == key {
                break;
            }
            at = (at + 1) & self.mask;
        }
        at
    }

    /// No block, as when the table was made.
    pub(crate) fn clear(&mut self) {
        self.keys.fill(EMPTY);
        self.places.fill(None);
        self.len = 0;
    }

    /// Blocks in the table.
    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    /// Where the block of `key` is.
    pub(crate) fn get(&self, key: u64) -> Option<Place> {
        self.places[self.slot(key)]
    }

    /// Enter the block of `key` at `place`. `false`, and nothing changed,
    /// if it is there already or the table holds all it may.
    pub(crate) fn insert(&mut self, key: u64, place: Place) -> bool {
        let at = self.slot(key);
        if self.keys[at] == key || self.len == self.most {
            return false;
        }
        (self.keys[at], self.places[at]) = (key, Some(place));
        self.len += 1;
        true
    }

    /// The block of `key` is at `place` now. `false`, and nothing changed,
    /// if the table does not hold it.
    pub(crate) fn put(&mut self, key: u64, place: Place) -> bool {
        let at = self.slot(key);
        if self.keys[at] != key {
            return false;
        }
        self.places[at] = Some(place);
        true
    }

    /// Take the block of `key` out; where it was.
    pub(crate) fn remove(&mut self, key: u64) -> Option<Place> {
        let mut hole = self.slot(key);
        let place = self.places[hole].take()?;
        self.keys[hole] = EMPTY;
        self.len -= 1;
        // Close the gap: each entry behind it that the gap would cut off
        // from its home moves up into it.
        // No run of entries is longer than the table.
        let mut at = hole;
        for _ in 0..=self.mask {
            at = (at + 1) & self.mask;
            if self.keys[at] == EMPTY {
                break;
            }
            let home = self.home(self.keys[at]);
            // Whether `home` lies cyclically in `(hole, at]`: then the entry
            // is still reachable, and stays.
            let reachable =
                (at.wrapping_sub(home) & self.mask) < (at.wrapping_sub(hole) & self.mask);
            if !reachable {
                self.keys[hole] = self.keys[at];
                self.places[hole] = self.places[at].take();
                self.keys[at] = EMPTY;
                hole = at;
            }
        }
        Some(place)
    }
}

#[cfg(test)]
#[path = "blocks_tests.rs"]
mod tests;
