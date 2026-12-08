// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a run took of a machine (contract S4), read from its counters by
//! [`Cover::read`](crate::Cover::read): a count for each row, and the
//! pairs of a leaf state and a signal that no state handled. Counts of
//! several runs add up to their union.

use crate::graph::Graph;
use crate::Tran;

/// A signal that arrived in a leaf state and that no state handled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Unhandled {
    /// The leaf state the machine was in.
    pub leaf: &'static str,
    /// The signal's name.
    pub signal: &'static str,
    /// The leaf's number among the states, and the signal's index: the
    /// order the pairs stand in.
    pub at: (usize, usize),
    /// How often it happened.
    pub count: u64,
}

impl Unhandled {
    /// The signal `signal` arrived `count` times in `leaf`, unhandled;
    /// `at` is the leaf's number and the signal's index.
    #[must_use]
    pub const fn new(
        leaf: &'static str,
        signal: &'static str,
        at: (usize, usize),
        count: u64,
    ) -> Self {
        Unhandled {
            leaf,
            signal,
            at,
            count,
        }
    }
}

/// What a run took: how often each row, and what no state handled.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
#[non_exhaustive]
pub struct Counts {
    /// How often each row was taken, by its index in the graph. A row
    /// without a counter ([`Row::counted`](crate::Row::counted)) has 0.
    pub rows: Vec<u64>,
    /// The unhandled pairs that were met, in model order of the leaf and
    /// then by the signal's index.
    pub unhandled: Vec<Unhandled>,
}

impl Counts {
    /// Counts of `rows` by row, and the `unhandled` pairs, which are put
    /// in their order.
    #[must_use]
    pub fn new(rows: Vec<u64>, mut unhandled: Vec<Unhandled>) -> Self {
        unhandled.sort_by_key(|u| u.at);
        Counts { rows, unhandled }
    }

    /// How often the row `tran` names was taken.
    #[must_use]
    pub fn taken(&self, tran: Tran) -> u64 {
        self.rows.get(tran.row() as usize).copied().unwrap_or(0)
    }

    /// The rows of `graph` that have a counter and were never taken, in
    /// model order.
    #[must_use]
    pub fn never<const N: usize>(&self, graph: &Graph<N>) -> Vec<Tran> {
        let rows = graph.rows();
        (0..u16::try_from(rows.len()).unwrap_or(u16::MAX))
            .map(Tran::at)
            .filter(|&t| rows[t.row() as usize].counted() && self.taken(t) == 0)
            .collect()
    }

    /// Add what another run of the same machine took: row by row, and
    /// pair by pair, the pairs kept in their order.
    pub fn add(&mut self, other: &Counts) {
        if self.rows.len() < other.rows.len() {
            self.rows.resize(other.rows.len(), 0);
        }
        for (mine, theirs) in self.rows.iter_mut().zip(&other.rows) {
            *mine += theirs;
        }
        for pair in &other.unhandled {
            match self.unhandled.iter_mut().find(|u| u.at == pair.at) {
                Some(u) => u.count += pair.count,
                None => self.unhandled.push(*pair),
            }
        }
        self.unhandled.sort_by_key(|u| u.at);
    }
}
