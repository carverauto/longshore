// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! State kept for diagnostics: what a program reads to report on itself,
//! and never to decide what to do next.
//!
//! Under `--cfg longshore_explore` it is zero-sized. The explorations replay
//! every state they visit from the start, so a diagnostic would be built and
//! updated on every replay for nothing; compiled out, it is not there to
//! cost anything, and a digest has nothing of it to leave out. Every other
//! build keeps it as it was.

/// A count kept for diagnostics. A `u64`; under `--cfg longshore_explore`
/// nothing, and it reads as 0.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(any(test, feature = "sim"), derive(Hash))]
#[non_exhaustive]
pub struct Count(#[cfg(not(longshore_explore))] u64);

impl Count {
    /// Nothing counted yet.
    #[cfg(not(longshore_explore))]
    pub const ZERO: Count = Count(0);
    /// Nothing counted yet.
    #[cfg(longshore_explore)]
    pub const ZERO: Count = Count();

    /// What has been counted; 0 under `--cfg longshore_explore`.
    #[inline]
    #[must_use]
    pub const fn get(self) -> u64 {
        #[cfg(not(longshore_explore))]
        {
            self.0
        }
        #[cfg(longshore_explore)]
        {
            0
        }
    }
}

impl core::ops::AddAssign<u64> for Count {
    #[inline]
    fn add_assign(&mut self, n: u64) {
        #[cfg(not(longshore_explore))]
        {
            self.0 += n;
        }
        #[cfg(longshore_explore)]
        {
            let _: u64 = n;
        }
    }
}

/// As the number it holds, so that a report reads the same whether it
/// holds a count or a `u64`.
impl core::fmt::Debug for Count {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&self.get(), f)
    }
}
