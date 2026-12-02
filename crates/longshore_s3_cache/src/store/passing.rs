// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The chunk table as a rewrite of the log goes over it: a cursor, and
//! for each chunk it has passed whether the new log has been told that
//! the chunk holds its block.
//!
//! The log in use names a chunk until it is told the chunk is free. A
//! chunk it names whose block is gone when the cursor passes is one the
//! new log never names: such chunks are counted, and while there is one
//! the two logs do not say the same.

use super::chunk::{DiskChunk, Use};
use super::disk::Disk;

impl Disk {
    /// No rewrite goes over the table: the cursor is at its start.
    pub(crate) fn unpass(&mut self) {
        (self.passed, self.unbased) = (0, 0);
    }

    /// Chunks the cursor has passed.
    pub(crate) const fn passed(&self) -> u32 {
        self.passed
    }

    /// Chunks the cursor has passed that the log in use names and the
    /// new one does not.
    pub(crate) const fn unbased(&self) -> u32 {
        self.unbased
    }

    /// The chunk at the cursor: what it keeps, if the log in use has
    /// been told it keeps a block. `None` when the cursor is through.
    pub(crate) fn cursor(&self) -> Option<Option<DiskChunk>> {
        let chunk = self.chunks.get(self.passed as usize)?;
        Some(Some(*chunk).filter(|c| c.state == Use::Kept && c.logged))
    }

    /// The cursor passes the chunk it is at: `told` if the new log has
    /// been told what it keeps.
    pub(crate) fn pass(&mut self, told: bool) {
        let Some(chunk) = self.chunks.get_mut(self.passed as usize) else {
            return;
        };
        chunk.based = told;
        // Named by the log in use, its block gone, and that log not yet
        // told so.
        if !told && chunk.logged && !chunk.freeing {
            self.unbased += 1;
        }
        self.passed += 1;
    }

    /// Whether the cursor has passed chunk `d`.
    pub(crate) const fn is_passed(&self, d: u32) -> bool {
        d < self.passed
    }

    /// Whether the new log has been told that chunk `d`, which the
    /// cursor has passed, holds its block.
    pub(crate) fn is_based(&self, d: u32) -> bool {
        d < self.passed && self.chunks.get(d as usize).is_some_and(|c| c.based)
    }

    /// The new log is told that chunk `d`, which the cursor has passed,
    /// holds its block.
    pub(crate) fn base(&mut self, d: u32) {
        if let Some(chunk) = self.chunks.get_mut(d as usize) {
            chunk.based = true;
        }
    }

    /// The log in use is told that chunk `d`, which the cursor has
    /// passed, is free: the new one was told too, if it named the chunk,
    /// and the two say the same of it from here.
    pub(crate) fn unbase(&mut self, d: u32) {
        if d >= self.passed {
            return;
        }
        let Some(chunk) = self.chunks.get_mut(d as usize) else {
            return;
        };
        if !core::mem::take(&mut chunk.based) {
            self.unbased = self.unbased.saturating_sub(1);
        }
    }
}

#[cfg(test)]
#[path = "passing_tests.rs"]
mod tests;
