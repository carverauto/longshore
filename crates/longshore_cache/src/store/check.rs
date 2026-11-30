// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The store's check at rest: whether its index and its tier agree.

use super::blocks::Place;
use super::key::BLOCK_BITS;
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

impl<P: Placement> Store<P> {
    /// Whether the store's books agree, with `x` the hold counts of its
    /// memory tier and `held` every chunk someone else holds at this
    /// moment, to fetch into or to read: every block's entry names the
    /// chunk that holds it and every such chunk is held, every block is of
    /// a path the store knows at its current version, each path counts
    /// exactly its blocks, no version is shared, and no chunk has leaked:
    /// each is free, holds a block, or is one of `held`.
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
            let path = self.paths.get(owner.path);
            let block = owner.key & ((1 << BLOCK_BITS) - 1);
            let of_path = path.used
                && path.version == owner.key >> BLOCK_BITS
                && block < block_count(path.size, self.cfg.block());
            if !of_path {
                return Some(PATH);
            }
        }
        if owned != self.blocks.len() {
            return Some(ENTRY);
        }
        // Chunks that hold no block and are not free: each is held by
        // someone, once however many hold it.
        let loose = |(k, e): (usize, &Extent)| {
            let first = held[..k].iter().all(|other| other.buf() != e.buf());
            first
                && self
                    .chunk_of(x, *e)
                    .is_some_and(|at| self.owners[at].key == 0)
        };
        let out = held
            .iter()
            .enumerate()
            .filter(|(k, e)| loose((*k, *e)))
            .count();
        if x.free_count() + owned + out != self.owners.len() {
            return Some(FREE);
        }
        self.paths_broken()
    }

    fn paths_broken(&self) -> Option<&'static str> {
        for (slot, path) in self.paths.iter() {
            let mine = |o: &&super::Owner| o.key != 0 && o.path == slot;
            let blocks = self.owners.iter().filter(mine).count();
            if path.blocks as usize != blocks || path.in_memory as usize != blocks {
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

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
