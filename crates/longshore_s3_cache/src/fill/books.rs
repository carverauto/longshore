// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The fills' own check of their books: every fetch has the requests
//! of its stage, a key, and while its requests wait a running claim of
//! its own; every request to the origin in flight holds its own chunk;
//! no two fetches are of the same block, and no two that wait their
//! turn ask the same of a path (one in flight may be beside them: a
//! request that came after it was sent may need a question of its
//! own); the counts are those of the table and within what the fills
//! are planned for; and each list holds the slots it is of, in its
//! order.

use super::fills::{Fills, Kind, Slot, Stage, NONE};
use crate::Broken;
use longshore_common::io::extents::Extents;

pub(crate) const COUNTS: &str = "the fetches are not as many as counted, or as claimed";
pub(crate) const BOUNDS: &str = "more is in flight, or waits, than the fills are planned for";
pub(crate) const FREE: &str = "the free slots are not those that hold no fetch";
pub(crate) const ROOM: &str = "the fetches that wait are not those in the list of the waiting";
pub(crate) const YOUNG: &str = "the blocks asked for once are not those listed, oldest first";
pub(crate) const LEGS: &str = "a fetch has not the requests in flight of its stage";
pub(crate) const CLAIM: &str = "a fetch whose requests wait has no running claim of its own";
pub(crate) const CHUNK: &str = "a request for a block has not a chunk of its own that is held";
pub(crate) const KEY: &str = "a fetch has no key, or one longer than the fills keep";
pub(crate) const TWICE: &str =
    "two fetches are of the same block, or two that wait their turn ask the same of a path";
pub(crate) const SPOILED: &str = "a fetch is spoiled that is no first sight in flight";

impl Fills {
    /// Whether the books agree, the claims' among them, given the holds
    /// `x` on the chunks of the cache's store. Meant for tests: it
    /// compares every fetch with every other.
    pub fn audit(&self, x: &Extents) -> Result<(), Broken> {
        self.claims.audit()?;
        let broken = self
            .slots_broken(x)
            .or_else(|| self.counts_broken())
            .or_else(|| self.free_broken())
            .or_else(|| self.room_broken())
            .or_else(|| self.young_broken());
        match broken {
            Some(what) => Err(Broken::new(what)),
            None => Ok(()),
        }
    }

    fn slots_broken(&self, x: &Extents) -> Option<&'static str> {
        for (at, slot) in self.slots.iter().enumerate() {
            let legs = slot.legs.iter().flatten().count();
            let block = matches!(slot.kind, Kind::Block { .. });
            let staged = match slot.stage {
                Stage::Free | Stage::Waiting => legs == 0 && !slot.young,
                // One asked for once is a block with its first request
                // in flight alone.
                Stage::Running => {
                    let once = block && slot.legs[1].is_none();
                    legs > 0 && (block || legs == 1) && (!slot.young || once)
                }
                // Only a block is asked a second time.
                Stage::Late => block && legs == 1 && !slot.young,
            };
            if !staged {
                return Some(LEGS);
            }
            if slot.spoiled && (slot.stage != Stage::Running || slot.kind != Kind::Sight) {
                return Some(SPOILED);
            }
            if slot.stage == Stage::Free {
                continue;
            }
            if slot.key_len == 0 || slot.key_len > self.sizes.key_max {
                return Some(KEY);
            }
            // A request for a block lands in a chunk; one for a path in
            // none.
            let chunks = slot.legs.iter().flatten().map(|leg| leg.chunk);
            let held = |chunk: Option<_>| chunk.map_or(!block, |chunk| block && x.is_live(chunk));
            if !chunks.clone().all(held) {
                return Some(CHUNK);
            }
            if slot.stage != Stage::Late && !self.claimed(slot) {
                return Some(CLAIM);
            }
            // No two requests land in one chunk: not the two of a fetch,
            // and not those of two.
            let own = matches!(slot.legs, [Some(one), Some(other)] if one.chunk == other.chunk);
            let earlier = &self.slots[..at];
            if (own && block) || earlier.iter().any(|other| shares(other, slot)) {
                return Some(CHUNK);
            }
            if (0..at).any(|other| self.twice(other, at)) {
                return Some(TWICE);
            }
        }
        None
    }

    /// Whether the fetch in `slot`, whose requests wait, has a running
    /// claim, and for a block the claim on that block.
    fn claimed(&self, slot: &Slot) -> bool {
        let named = match slot.kind {
            Kind::Block { version, block, .. } => {
                self.claims.claimed(version, block) == Some(slot.claim)
            }
            Kind::Sight | Kind::Confirm { .. } => true,
        };
        named && self.claims.running(slot.claim)
    }

    /// Whether the fetches in slots `one` and `other` are of the same
    /// thing: requests wait for both, on one claim, or both wait their
    /// turn to ask the same question about one path: its first sight, or
    /// whether it is still at one version. Every request joins one that
    /// waits; one sent is joined only by those whose mode takes its
    /// answer, so another may be asked beside it.
    fn twice(&self, one: usize, other: usize) -> bool {
        let (earlier, later) = (&self.slots[one], &self.slots[other]);
        let waits =
            |slot: &Slot| matches!(slot.stage, Stage::Waiting | Stage::Running) && !slot.spoiled;
        if !waits(earlier) || !waits(later) {
            return false;
        }
        let unsent = |slot: &Slot| slot.stage == Stage::Waiting;
        let block = matches!(earlier.kind, Kind::Block { .. });
        let asks = !block && unsent(earlier) && unsent(later) && earlier.kind == later.kind;
        earlier.claim == later.claim || (asks && self.path(one) == self.path(other))
    }

    fn counts_broken(&self) -> Option<&'static str> {
        let count = |stage: Stage| self.slots.iter().filter(|s| s.stage == stage).count() as u32;
        let (queued, flying, late) = (
            count(Stage::Waiting),
            count(Stage::Running),
            count(Stage::Late),
        );
        let second = |slot: &&Slot| slot.stage == Stage::Running && slot.legs[1].is_some();
        let both = |slot: &&Slot| second(slot) && slot.legs[0].is_some();
        let extras = late + self.slots.iter().filter(both).count() as u32;
        if (queued, flying, extras) != (self.queued, self.flying, self.extras) {
            return Some(COUNTS);
        }
        // Each fetch whose requests wait has one claim, and no other
        // claim is running.
        if queued + flying != self.claims.fetching() {
            return Some(COUNTS);
        }
        let sizes = &self.sizes;
        let within = flying <= sizes.fills && queued <= sizes.room && extras <= sizes.races;
        (!within).then_some(BOUNDS)
    }

    /// The free slots are those that hold no fetch, each once.
    fn free_broken(&self) -> Option<&'static str> {
        let free = |slot: &&Slot| slot.stage == Stage::Free;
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

    /// Those that wait are in their list, each once, the last of them
    /// last.
    fn room_broken(&self) -> Option<&'static str> {
        let (mut at, mut last, mut listed) = (self.room.0, NONE, 0);
        for _ in 0..=self.slots.len() {
            let Some(slot) = self.slots.get(at as usize) else {
                break;
            };
            if slot.stage != Stage::Waiting {
                return Some(ROOM);
            }
            (last, at, listed) = (at, slot.next, listed + 1);
        }
        (at != NONE || last != self.room.1 || listed != self.queued).then_some(ROOM)
    }

    /// The blocks asked for once are in their list, each once, linked
    /// both ways, none sent before the one ahead of it.
    fn young_broken(&self) -> Option<&'static str> {
        let all = self.slots.iter().filter(|slot| slot.young).count();
        let (mut at, mut last, mut listed, mut sent) = (self.young.0, NONE, 0, 0);
        for _ in 0..=self.slots.len() {
            let Some(slot) = self.slots.get(at as usize) else {
                break;
            };
            let since = slot.legs[0].map_or(0, |leg| leg.since);
            if !slot.young || slot.before != last || since < sent {
                return Some(YOUNG);
            }
            (last, at, listed, sent) = (at, slot.next, listed + 1, since);
        }
        (at != NONE || last != self.young.1 || listed != all).then_some(YOUNG)
    }
}

/// Whether a request of `one` and a request of `other` land in the
/// same chunk.
fn shares(one: &Slot, other: &Slot) -> bool {
    let chunks = |slot: &Slot| slot.legs.into_iter().flatten().filter_map(|leg| leg.chunk);
    chunks(one).any(|chunk| chunks(other).any(|theirs| theirs == chunk))
}

#[cfg(test)]
#[path = "books_tests.rs"]
mod tests;
