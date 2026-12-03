// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A write of a path answered while fetches of it are in flight.
//!
//! A request sent to the origin before a write of its path landed may be
//! answered with the object as it was before the write. A block's fetch
//! and a question whether the path is still at a version name the
//! version they are of, and the cache forgets the path or learns the
//! written version before it answers the write: what they bring is then
//! of a version the path has left, and is entered under none. A first
//! sight names none, and would teach the cache the old object again.
//! So a sight in flight when the write is answered is spoiled: its
//! requests are told the object changed, and look again; what its
//! answer says is not learned; and a request that comes meanwhile asks
//! anew rather than joining it. One that waits its turn is sent after
//! the write was answered, and is left as it is.

use super::fills::{Fills, Kind, Stage};
use crate::store::Path;

impl Fills {
    /// A write of `path` was answered, or a client said it wrote the
    /// object at the origin: every first sight of the path in flight is
    /// spoiled. How many were.
    pub fn spoil(&mut self, path: Path<'_>) -> u32 {
        let mut spoiled = 0;
        for at in 0..self.slots.len() {
            let slot = self.slots[at];
            let asked = slot.stage == Stage::Running && slot.kind == Kind::Sight;
            if asked && !slot.spoiled && self.path(at) == path {
                self.slots[at].spoiled = true;
                spoiled += 1;
            }
        }
        self.counts.spoiled += u64::from(spoiled);
        spoiled
    }
}
