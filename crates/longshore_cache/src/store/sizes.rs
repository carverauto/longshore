// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! How large a store is, and its share of the backend.

use crate::ConfigError;
use longshore_common::io::extents::Extents;
use longshore_common::io::Limits;

/// The smallest and the largest block, and the block unless set.
pub const BLOCK_MIN: u32 = 64 << 10;
/// See [`BLOCK_MIN`].
pub const BLOCK_MOST: u32 = 16 << 20;
/// See [`BLOCK_MIN`].
pub const BLOCK_DEFAULT: u32 = 1 << 20;

/// The longest object key a store keeps, in bytes: S3's own limit.
pub const KEY_MOST: u32 = 1024;

/// The counts a store is planned with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StoreSizes {
    pub(crate) memory: u32,
    pub(crate) paths: u32,
    pub(crate) key_max: u32,
    pub(crate) block: u32,
    pub(crate) seed: u64,
}

impl StoreSizes {
    /// A memory tier of `memory` chunks, and `paths` objects known at
    /// once. Blocks of [`BLOCK_DEFAULT`] bytes, keys of up to [`KEY_MOST`]
    /// bytes.
    #[must_use]
    pub const fn new(memory: u32, paths: u32) -> StoreSizes {
        StoreSizes {
            memory,
            paths,
            key_max: KEY_MOST,
            block: BLOCK_DEFAULT,
            seed: 0,
        }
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
}

impl StoreConfig {
    /// `limits` with room for a store of `sizes`, and the store's share.
    ///
    /// The memory tier is `memory` buffers of the block-aligned class, of
    /// one block each: what a socket sends from and a direct write takes.
    /// The class has one size, so a backend whose class is taken at
    /// another size is refused.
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
        if s.paths == 0 || s.key_max == 0 || s.key_max > KEY_MOST {
            return Err(ConfigError::Paths);
        }
        if limits.aligned_buffers() != 0 && limits.aligned_buffer_size() != s.block {
            return Err(ConfigError::ClassSize);
        }
        let chunks = limits
            .aligned_buffers()
            .checked_add(s.memory)
            .ok_or(ConfigError::ClassSize)?;
        let out = limits
            .with_block_size(direct)
            .with_aligned_buffer_size(s.block)
            .with_aligned_buffers(chunks);
        if !crate::config::buffers_fit(&out) {
            return Err(ConfigError::ClassSize);
        }
        let config = StoreConfig {
            sizes,
            aligned_base: limits.aligned_buffers(),
        };
        Ok((out, config))
    }

    /// Chunks of the memory tier.
    #[must_use]
    pub const fn memory(&self) -> u32 {
        self.sizes.memory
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
        Extents::new(limits.aligned(self.aligned_base), self.sizes.memory)
    }
}
