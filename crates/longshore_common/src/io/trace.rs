// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The hash a deterministic run is known by: every event folded into one
//! number, the same for the same seed and the same calls.

/// What a trace starts from.
pub(crate) const START: u64 = 0xcbf2_9ce4_8422_2325;

/// A run's trace: every completion folded in. Kept for tests that compare
/// runs, a diagnostic: under `--cfg longshore_explore` it is zero-sized and
/// reads as [`START`] (see [`crate::diag`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Trace(#[cfg(not(longshore_explore))] u64);

impl Trace {
    #[cfg(not(longshore_explore))]
    pub(crate) const NEW: Trace = Trace(START);
    #[cfg(longshore_explore)]
    pub(crate) const NEW: Trace = Trace();

    /// Fold `parts` in, in order.
    #[inline]
    pub(crate) fn fold(&mut self, parts: &[u64]) {
        #[cfg(not(longshore_explore))]
        fold(&mut self.0, parts);
        #[cfg(longshore_explore)]
        let _: &[u64] = parts;
    }

    /// The hash so far.
    #[inline]
    pub(crate) const fn get(self) -> u64 {
        #[cfg(not(longshore_explore))]
        {
            self.0
        }
        #[cfg(longshore_explore)]
        {
            START
        }
    }
}

/// Fold `parts` into `trace`, in order.
#[inline]
pub(crate) fn fold(trace: &mut u64, parts: &[u64]) {
    for part in parts {
        *trace = (*trace ^ part).wrapping_mul(0x0000_0100_0000_01b3);
    }
}
