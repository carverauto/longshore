// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the fills count for the program that drives them. Read to
//! report, never to decide: under `--cfg longshore_explore` every count
//! is 0.

use super::claims::{Failure, Outcome};
use longshore_common::diag::Count;

/// The fills' counts since they were built: fetches by how they began
/// and how they ended.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct FillCounts {
    pub(crate) blocks: Count,
    pub(crate) sights: Count,
    pub(crate) confirms: Count,
    pub(crate) filled: Count,
    pub(crate) changed: Count,
    pub(crate) refused: Count,
    pub(crate) wrong: Count,
    pub(crate) lost: Count,
    pub(crate) unkept: Count,
    pub(crate) waited: Count,
    pub(crate) races: Count,
    pub(crate) raced: Count,
    pub(crate) spoiled: Count,
}

impl FillCounts {
    /// Fetches of a block that were started.
    #[must_use]
    pub const fn blocks(&self) -> u64 {
        self.blocks.get()
    }

    /// First sights of a path that were started.
    #[must_use]
    pub const fn sights(&self) -> u64 {
        self.sights.get()
    }

    /// Questions whether a path is still at a version that were asked.
    #[must_use]
    pub const fn confirms(&self) -> u64 {
        self.confirms.get()
    }

    /// Fetches that ended well: a block entered, a path learned, or a
    /// version confirmed.
    #[must_use]
    pub const fn filled(&self) -> u64 {
        self.filled.get()
    }

    /// Fetches that found the object at another version than they named.
    #[must_use]
    pub const fn changed(&self) -> u64 {
        self.changed.get()
    }

    /// Fetches the origin answered with a status that is no success: an
    /// object that is gone among them.
    #[must_use]
    pub const fn refused(&self) -> u64 {
        self.refused.get()
    }

    /// Fetches answered with a success that was not what was asked for:
    /// short, of another range, or of bytes its checksum does not match.
    #[must_use]
    pub const fn wrong(&self) -> u64 {
        self.wrong.get()
    }

    /// Fetches that got no answer.
    #[must_use]
    pub const fn lost(&self) -> u64 {
        self.lost.get()
    }

    /// Fetches that ended well and that the store did not keep.
    #[must_use]
    pub const fn unkept(&self) -> u64 {
        self.unkept.get()
    }

    /// Fetches that waited their turn before they were sent.
    #[must_use]
    pub const fn waited(&self) -> u64 {
        self.waited.get()
    }

    /// Second requests sent for a block whose first ran long.
    #[must_use]
    pub const fn races(&self) -> u64 {
        self.races.get()
    }

    /// Fetches whose block the second request brought first.
    #[must_use]
    pub const fn raced(&self) -> u64 {
        self.raced.get()
    }

    /// First sights in flight when a write of their path was answered,
    /// whose answers were not kept.
    #[must_use]
    pub const fn spoiled(&self) -> u64 {
        self.spoiled.get()
    }

    /// One fetch more ended with `outcome`.
    pub(super) fn ended(&mut self, outcome: Outcome) {
        let count = match outcome {
            Outcome::Filled => &mut self.filled,
            Outcome::Failed(Failure::Changed) => &mut self.changed,
            Outcome::Failed(Failure::Origin(_)) => &mut self.refused,
            Outcome::Failed(Failure::Body) => &mut self.wrong,
            Outcome::Failed(Failure::Transport) => &mut self.lost,
            Outcome::Failed(Failure::Unkept) => &mut self.unkept,
        };
        *count += 1;
    }
}
