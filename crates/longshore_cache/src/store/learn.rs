// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the store knows of each object: learned from the origin, confirmed,
//! changed and forgotten.

use super::blocks::Place;
use super::key::block_key;
use super::paths::HEADS_UNKNOWN;
use super::tier::DiskState;
use super::{
    block_count, Known, Path, Placement, Store, StoreError, Version, BLOCKS_MOST, ETAG_MOST,
    VERSIONS_MOST,
};
use longshore_common::io::extents::Extents;

impl<P: Placement> Store<P> {
    /// What the store knows of `path`.
    #[must_use]
    pub fn known(&self, path: Path<'_>) -> Option<Known<'_>> {
        let at = self.paths.find(path.origin, path.key)?;
        let slot = self.paths.get(at);
        Some(Known {
            version: Version(slot.version),
            etag: slot.etag(),
            size: slot.size,
            confirmed_ns: slot.confirmed_ns,
            headers: self.paths.heads(at),
        })
    }

    /// The origin says `version` of `path` is described by `lines`, the
    /// headers of its answer about it that describe the object (see
    /// [`Known::headers`]), in the order given. They replace what was
    /// known of it. Lines that do not fit the path's room, or one that is
    /// not a header, leave them not known: the object's reads are then
    /// relayed, as nothing of it is served without them. `false`, and
    /// nothing changed, if the path is not known at `version`.
    pub fn describe<'h, I>(&mut self, path: Path<'_>, version: Version, lines: I) -> bool
    where
        I: IntoIterator<Item = (&'h [u8], &'h [u8])>,
    {
        let Some(slot) = self.paths.find(path.origin, path.key) else {
            return false;
        };
        if self.paths.get(slot).version != version.0 {
            return false;
        }
        self.paths.describe(slot, lines)
    }

    /// What describes `version` of `path` is not known: the lines the
    /// origin gave did not come whole.
    pub fn undescribe(&mut self, path: Path<'_>, version: Version) {
        if let Some(slot) = self.paths.find(path.origin, path.key) {
            let known = self.paths.get_mut(slot);
            if known.version == version.0 {
                known.heads_len = HEADS_UNKNOWN;
            }
        }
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
        if self.taking_back() {
            return Err(StoreError::NotReady);
        }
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
        self.counts.versions += 1;
        let known = self.paths.get_mut(slot);
        known.etag[..etag.len()].copy_from_slice(etag);
        known.etag_len = etag.len() as u8;
        (known.version, known.size, known.confirmed_ns) = (version, size, now_ns);
        // A log that named the slot named another object, or version.
        known.named = 0;
        // Nor is what described the old object known of the new.
        known.heads_len = HEADS_UNKNOWN;
        Ok(Version(version))
    }

    /// Whether the store keeps a log and has not yet taken the old one
    /// back, or given it up: what it holds is the log's to say first.
    fn taking_back(&self) -> bool {
        let pending = |tier: &super::Tier| {
            tier.log.is_some() && matches!(tier.state, DiskState::Closed | DiskState::Opening)
        };
        self.tier.as_ref().is_some_and(pending)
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
        self.counts.paths_given_up += 1;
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

    /// Drop every cached block of the path in `slot`, of either tier: a
    /// walk of its block numbers that ends at the last one cached, so an
    /// object with nothing cached costs nothing.
    pub(super) fn drop_blocks(&mut self, x: &mut Extents, slot: u32) {
        let known = *self.paths.get(slot);
        let count = block_count(known.size, self.cfg.block());
        for n in 0..count {
            if self.paths.get(slot).blocks == 0 {
                break;
            }
            match self.blocks.get(block_key(Version(known.version), n as u32)) {
                Some(Place::Memory(chunk)) => self.evict(x, chunk),
                Some(Place::Disk(d)) => self.drop_disk(d),
                None => continue,
            }
            self.counts.invalidated += 1;
        }
    }
}
