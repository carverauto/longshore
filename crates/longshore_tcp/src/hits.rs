// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A table of counts, a row for each state and a column for each event:
//! what the coverage of each state table is kept in.

/// How often each of `C` events came in each of `R` states. Counted in
/// debug builds only.
/// A table of counts kept for diagnostics: none under `--cfg
/// longshore_explore`, where it holds nothing and reads as 0
/// (`longshore_common::diag`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Hits<const R: usize, const C: usize>(
    #[cfg(not(longshore_explore))] [[u32; C]; R],
);

impl<const R: usize, const C: usize> Hits<R, C> {
    /// Nothing counted.
    #[cfg(not(longshore_explore))]
    pub(crate) const NONE: Hits<R, C> = Hits([[0; C]; R]);
    /// Nothing counted.
    #[cfg(longshore_explore)]
    pub(crate) const NONE: Hits<R, C> = Hits();

    /// The count of `col` in `row`.
    #[cfg_attr(
        longshore_explore,
        expect(
            clippy::trivially_copy_pass_by_ref,
            reason = "zero-sized under --cfg longshore_explore, a table of counts otherwise"
        )
    )]
    pub(crate) const fn get(&self, row: usize, col: usize) -> u32 {
        #[cfg(not(longshore_explore))]
        {
            self.0[row][col]
        }
        #[cfg(longshore_explore)]
        {
            let _: (usize, usize) = (row, col);
            0
        }
    }

    /// Count `col` in `row`, in a debug build.
    #[inline]
    pub(crate) fn count(&mut self, row: usize, col: usize) {
        #[cfg(not(longshore_explore))]
        if cfg!(debug_assertions) {
            let cell = &mut self.0[row][col];
            *cell = cell.saturating_add(1);
        }
        #[cfg(longshore_explore)]
        let _: (usize, usize) = (row, col);
    }

    /// Add what `other` counted.
    #[cfg_attr(
        longshore_explore,
        expect(
            clippy::trivially_copy_pass_by_ref,
            reason = "zero-sized under --cfg longshore_explore, a table of counts otherwise"
        )
    )]
    pub(crate) fn add(&mut self, other: &Hits<R, C>) {
        #[cfg(not(longshore_explore))]
        for (row, more) in self.0.iter_mut().zip(other.0.iter()) {
            for (cell, n) in row.iter_mut().zip(more.iter()) {
                *cell = cell.saturating_add(*n);
            }
        }
        #[cfg(longshore_explore)]
        let _: &Hits<R, C> = other;
    }
}
