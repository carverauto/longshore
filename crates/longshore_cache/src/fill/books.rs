// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The fills' own check of their books: every fetch in flight has a
//! claim of its own that is still running, a key, and for a block a
//! chunk it holds; no two are of the same thing; and the slots that
//! hold none are the free ones.

use super::fills::{Fetch, Fills, Slot, NONE};
use crate::Broken;
use longshore_common::io::extents::Extents;

pub(crate) const FLYING: &str = "the fetches in flight are not as many as counted, or as claimed";
pub(crate) const FREE: &str = "the free slots are not those that hold no fetch";
pub(crate) const CLAIM: &str = "a fetch in flight has no running claim of its own";
pub(crate) const CHUNK: &str = "a block is being fetched into a chunk nobody holds";
pub(crate) const KEY: &str = "a fetch in flight has no key, or one longer than the fills keep";
pub(crate) const TWICE: &str = "two fetches in flight are of the same block, or the same path";

impl Fills {
    /// Whether the books agree, the claims' among them, given the holds
    /// `x` on the chunks of the cache's store. Meant for tests: it
    /// compares every fetch with every other.
    pub fn audit(&self, x: &Extents) -> Result<(), Broken> {
        self.claims.audit()?;
        match self.broken(x) {
            Some(what) => Err(Broken::new(what)),
            None => Ok(()),
        }
    }

    fn broken(&self, x: &Extents) -> Option<&'static str> {
        let mut flying = 0;
        for (at, slot) in self.slots.iter().enumerate() {
            let claim = match slot.fetch {
                Fetch::Free => continue,
                Fetch::Block {
                    claim,
                    version,
                    block,
                    chunk,
                    ..
                } => {
                    if !x.is_live(chunk) {
                        return Some(CHUNK);
                    }
                    // The claim on its block is this one.
                    if self.claims.claimed(version, block) != Some(claim) {
                        return Some(CLAIM);
                    }
                    claim
                }
                Fetch::Sight { claim } => claim,
            };
            flying += 1;
            if !self.claims.running(claim) {
                return Some(CLAIM);
            }
            if slot.key_len == 0 || slot.key_len > self.sizes.key_max {
                return Some(KEY);
            }
            let twice = |(other, earlier): (usize, &Slot)| {
                same_claim(earlier, slot) || self.same_sight(other, at)
            };
            if self.slots[..at].iter().enumerate().any(twice) {
                return Some(TWICE);
            }
        }
        if flying != self.flying || flying != self.claims.fetching() {
            return Some(FLYING);
        }
        self.free_broken()
    }

    /// Whether slots `one` and `other` both hold the first sight of the
    /// same path.
    fn same_sight(&self, one: usize, other: usize) -> bool {
        let sight = |at: usize| matches!(self.slots[at].fetch, Fetch::Sight { .. });
        sight(one) && sight(other) && self.path(one) == self.path(other)
    }

    /// The free slots are those that hold no fetch, each once.
    fn free_broken(&self) -> Option<&'static str> {
        let free = |slot: &&Slot| slot.fetch == Fetch::Free;
        let all = self.slots.iter().filter(free).count();
        let (mut at, mut listed) = (self.free, 0);
        for _ in 0..=self.slots.len() {
            let Some(slot) = self.slots.get(at as usize) else {
                break;
            };
            if !free(&slot) {
                return Some(FREE);
            }
            (at, listed) = (slot.next, listed + 1);
        }
        (at != NONE || listed != all).then_some(FREE)
    }
}

/// Whether two slots hold fetches with the same claim.
fn same_claim(one: &Slot, other: &Slot) -> bool {
    let claim = |slot: &Slot| match slot.fetch {
        Fetch::Free => None,
        Fetch::Block { claim, .. } | Fetch::Sight { claim } => Some(claim),
    };
    claim(one).is_some() && claim(one) == claim(other)
}

#[cfg(test)]
#[path = "books_tests.rs"]
mod tests;
