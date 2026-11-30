// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! How large a cache is: what [`crate::CacheConfig::plan`] adds to `Limits`.

/// The counts a cache is planned with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CacheSizes {
    pub(crate) conns: u32,
    pub(crate) token_base: u64,
}

impl CacheSizes {
    /// `conns` client connections at once. Tokens from 0.
    #[must_use]
    pub const fn new(conns: u32) -> CacheSizes {
        CacheSizes {
            conns,
            token_base: 0,
        }
    }

    /// The first backend token the cache uses; it takes
    /// [`crate::CacheConfig::tokens`] from there.
    #[must_use]
    pub const fn with_token_base(mut self, base: u64) -> CacheSizes {
        self.token_base = base;
        self
    }
}
