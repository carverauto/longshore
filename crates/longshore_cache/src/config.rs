// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The plan: a cache's share of the backend.

use crate::CacheSizes;
use longshore_common::io::Limits;

/// The smallest small buffer a cache takes: a request head worth reading
/// fits, and so does every answer the cache writes itself.
pub const HEAD_MIN: u32 = 1024;

/// The largest request head read, whatever the small buffers' size: what
/// the head parser's offsets hold.
pub const HEAD_MOST: u32 = 65_535;

/// Backend tokens a connection or the listener takes: its kind is the
/// token's place among them.
pub(crate) const TOKENS_EACH: u64 = 8;

/// Why a plan was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConfigError {
    /// No connection was asked for.
    Zero,
    /// The pool's small buffers are shorter than [`HEAD_MIN`], the pool's
    /// block-aligned buffers are taken at a size that is not a store's
    /// block, or the pool would have more buffers than a `u32` names.
    ClassSize,
    /// The cache's tokens overflow, or a count of sockets or operations
    /// does.
    Tokens,
    /// A store's block is not a power of two from 64 KiB to 16 MiB, or
    /// not a multiple of the backend's block for direct I/O.
    Block,
    /// A store was asked to know no path, or keys of no byte or of more
    /// than 1,024.
    Paths,
    /// A store's disk tier has no drive, more drives than chunks, or no
    /// read or no write in flight at once.
    Disk,
    /// A store is to save its memory tier at a planned stop, and its
    /// disk tier keeps no log or has fewer chunks than the memory tier:
    /// there would not be room for all of it.
    Save,
}

/// A cache's share of the backend: what [`CacheConfig::plan`] added.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CacheConfig {
    pub(crate) sizes: CacheSizes,
    /// The listener's socket; the connections' follow it.
    pub(crate) sock_base: u32,
    /// Position of the first of the cache's small buffers in their class:
    /// connection `i` receives into `2 * i` and answers from `2 * i + 1`
    /// from there.
    pub(crate) small_base: u32,
    pub(crate) head_max: u32,
}

impl CacheConfig {
    /// `limits` with room for a cache of `sizes`, and the cache's share.
    /// Build the backend from the returned `Limits`, or from `Limits`
    /// planned further on top of them, and give those to
    /// [`crate::Cache::new`].
    ///
    /// The cache takes a socket for its listener and one a connection, two
    /// small buffers a connection, and two operations a connection and
    /// two for the listener.
    pub fn plan(limits: Limits, sizes: CacheSizes) -> Result<(Limits, CacheConfig), ConfigError> {
        let conns = sizes.conns;
        if conns == 0 {
            return Err(ConfigError::Zero);
        }
        let size = limits.small_buffer_size();
        if size < HEAD_MIN {
            return Err(ConfigError::ClassSize);
        }
        let slots = conns.checked_add(1).ok_or(ConfigError::Tokens)?;
        let tokens = u64::from(slots) * TOKENS_EACH;
        let _: u64 = sizes
            .token_base
            .checked_add(tokens)
            .ok_or(ConfigError::Tokens)?;
        let add = |have: u32, more: u32| have.checked_add(more).ok_or(ConfigError::Tokens);
        let twice = conns.checked_mul(2).ok_or(ConfigError::Tokens)?;
        let out = limits
            .with_sockets_max(add(limits.sockets_max(), slots)?)
            .with_small_buffers(
                limits
                    .small_buffers()
                    .checked_add(twice)
                    .ok_or(ConfigError::ClassSize)?,
            )
            .with_ops_max(add(limits.ops_max(), add(twice, 2)?)?);
        if !buffers_fit(&out) {
            return Err(ConfigError::ClassSize);
        }
        let config = CacheConfig {
            sizes,
            sock_base: limits.sockets_max(),
            small_base: limits.small_buffers(),
            head_max: size.min(HEAD_MOST),
        };
        Ok((out, config))
    }

    /// The first backend token of the cache.
    #[must_use]
    pub const fn token_base(&self) -> u64 {
        self.sizes.token_base
    }

    /// How many backend tokens the cache uses, from
    /// [`CacheConfig::token_base`]: eight a connection and eight for the
    /// listener. Route a completion with a token in that range to
    /// [`crate::Cache::on_completion`].
    #[must_use]
    pub const fn tokens(&self) -> u64 {
        (self.sizes.conns as u64 + 1) * TOKENS_EACH
    }

    /// Connections at once.
    #[must_use]
    pub const fn conns(&self) -> u32 {
        self.sizes.conns
    }

    /// The longest request head the cache reads, in bytes.
    #[must_use]
    pub const fn head_max(&self) -> u32 {
        self.head_max
    }
}

/// Whether every buffer of `l` can be named by a `u32`, as `Limits`
/// requires.
pub(crate) fn buffers_fit(l: &Limits) -> bool {
    l.buffers()
        .checked_add(l.small_buffers())
        .and_then(|n| n.checked_add(l.aligned_buffers()))
        .and_then(|n| n.checked_add(l.ring_buffers()))
        .and_then(|n| n.checked_add(l.area_pages()))
        .is_some()
}
