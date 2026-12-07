// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Coverage (contract S4): a counter for each row of a machine and for
//! each pair of a leaf state and a signal no state handled, in a static
//! table beside the machine, outside its state. Counting is compiled only
//! with the feature `cover`.

use crate::counts::{Counts, Unhandled};
use crate::graph::{Graph, Kind};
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
    signal: fn(usize) -> &'static str,
}

impl<const R: usize, const U: usize> Cover<R, U> {
    /// Counters at zero, for a machine whose signal of index `i` is
    /// named `signal(i)` ([`Signal::name`](crate::Signal::name)).
    #[must_use]
    pub const fn new(signal: fn(usize) -> &'static str) -> Self {
        Cover {
            rows: [const { AtomicU32::new(0) }; R],
            unhandled: [const { AtomicU32::new(0) }; U],
            signal,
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
        let _: u16 = row;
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
        let _: (u8, usize, usize) = (leaf, signal, signals);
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

    /// What was counted, for the machine whose graph is `graph`: the
    /// count of each row, and each pair of a leaf state and a signal no
    /// state handled that was met, in model order of the leaf and then
    /// by the signal's index.
    #[must_use]
    pub fn read(&self, graph: &Graph<R>) -> Counts {
        let rows = self
            .rows
            .iter()
            .map(|c| u64::from(c.load(Ordering::Relaxed)))
            .collect();
        let states = graph.rows().iter().filter(|r| r.kind == Kind::State);
        let signals = U.checked_div(states.clone().count()).unwrap_or(0);
        let mut unhandled = Vec::new();
        for (leaf, state) in states.enumerate() {
            for signal in 0..signals {
                let count = self
                    .unhandled
                    .get(leaf * signals + signal)
                    .map_or(0, |c| u64::from(c.load(Ordering::Relaxed)));
                if count > 0 {
                    let name = (self.signal)(signal);
                    unhandled.push(Unhandled::new(state.name, name, (leaf, signal), count));
                }
            }
        }
        Counts::new(rows, unhandled)
    }

    /// Every counter back to zero.
    pub fn reset(&self) {
        for count in self.rows.iter().chain(&self.unhandled) {
            count.store(0, Ordering::Relaxed);
        }
    }
}
