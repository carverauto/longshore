// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What names a cached block: the version of its object, and its number.

/// Bits of a block's key that hold its number; the rest hold its version.
pub(crate) const BLOCK_BITS: u32 = 24;

/// The most blocks of one object the cache keeps: an object of more is not
/// cached. At the 1 MiB block that is 16 TiB.
pub const BLOCKS_MOST: u64 = 1 << BLOCK_BITS;

/// The most versions a store ever names: at ten thousand new versions a
/// second, three years' worth. A number is never given twice.
pub const VERSIONS_MOST: u64 = 1 << 40;

/// An object at one ETag, as a store numbered it. A number is never given
/// to another version, so a block found by it is that version's or
/// nothing.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Version(pub(crate) u64);

impl Version {
    /// The number: from 1, below [`VERSIONS_MOST`].
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The key of block `block` of `version`: one word, never 0. `block` is
/// below [`BLOCKS_MOST`]: a higher one would be the key of a block of
/// another version.
pub(crate) const fn block_key(version: Version, block: u32) -> u64 {
    (version.0 << BLOCK_BITS) + block as u64
}
