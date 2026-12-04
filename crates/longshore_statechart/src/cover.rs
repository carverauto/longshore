// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Coverage (contract S4): a counter for each row of a machine and for
//! each pair of a leaf state and a signal no state handled, in a static
//! table beside the machine, outside its state. Counting is compiled only
//! with the feature `cover`.

use crate::Tran;
use core::sync::atomic::{AtomicU32, Ordering};

/// Whether counting is compiled in. A bench asserts that it is not.
pub const COVER_ON: bool = cfg!(feature = "cover");

/// The counters of a machine of `R` rows, and `U` pairs of a state and a
/// signal.
#[derive(Debug)]
pub struct Cover<const R: usize, const U: usize> {
    rows: [AtomicU32; R],
    unhandled: [AtomicU32; U],
}

impl<const R: usize, const U: usize> Default for Cover<R, U> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const R: usize, const U: usize> Cover<R, U> {
    /// Counters at zero.
    #[must_use]
    pub const fn new() -> Self {
        Cover {
            rows: [const { AtomicU32::new(0) }; R],
            unhandled: [const { AtomicU32::new(0) }; U],
        }
    }

    /// The row `row` was taken.
    #[inline]
    pub fn hit(&self, row: u16) {
        #[cfg(feature = "cover")]
        if let Some(count) = self.rows.get(row as usize) {
            let _: u32 = count.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(not(feature = "cover"))]
        let _ = row;
    }

    /// No state handled the signal of index `signal`, of `signals`, that
    /// arrived in the leaf of number `leaf`.
    #[inline]
    pub fn miss(&self, leaf: u8, signal: usize, signals: usize) {
        #[cfg(feature = "cover")]
        if let Some(count) = self.unhandled.get(leaf as usize * signals + signal) {
            let _: u32 = count.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(not(feature = "cover"))]
        let _ = (leaf, signal, signals);
    }

    /// How often the row `tran` names was taken.
    #[must_use]
    pub fn count(&self, tran: Tran) -> u32 {
        self.rows
            .get(tran.row() as usize)
            .map_or(0, |c| c.load(Ordering::Relaxed))
    }

    /// How often the signal of index `signal`, of `signals`, arrived in
    /// the leaf of number `leaf` and no state handled it.
    #[must_use]
    pub fn missed(&self, leaf: u8, signal: usize, signals: usize) -> u32 {
        self.unhandled
            .get(leaf as usize * signals + signal)
            .map_or(0, |c| c.load(Ordering::Relaxed))
    }

    /// Every counter back to zero.
    pub fn reset(&self) {
        for count in self.rows.iter().chain(&self.unhandled) {
            count.store(0, Ordering::Relaxed);
        }
    }
}
