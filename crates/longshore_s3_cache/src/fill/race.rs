// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A slow fetch raced once: a block that has been in flight longer than
//! nine in ten of the latest fetches took is asked of the origin a
//! second time, into a second chunk, and the first of the two to end
//! well is the block.
//!
//! The delay is the cache's own: the times its latest fetches of a
//! block took, from the request to the block, and nothing an origin
//! says. Nothing is stopped: the request that loses runs to its end,
//! holds its chunk until then, and is judged like any other, with
//! nobody waiting for it.
//!
//! A block is asked for twice at most. Second requests go beside the
//! number of fetches the fills are planned for, and have a bound of
//! their own: a block that is due while as many are in flight waits for
//! one of them to end. One that is due when the cache's store has no
//! chunk for it, or the origin's store takes no request, is not raced.

use super::fills::{Fills, NONE};
use super::parts::Parts;
use crate::store::Placement;
use longshore_common::io::Io;

/// How many of its latest fetches of a block a cache chooses the delay
/// from.
pub const RACE_SAMPLES: usize = 64;

/// How long a fetch runs before it is asked a second time, until a
/// cache has fetched [`RACE_SAMPLES`] blocks: half a second.
pub const RACE_FIRST_NS: u64 = 500_000_000;

/// The place, among the latest times in order, of the one nine in ten
/// are no longer than.
const NINE_IN_TEN: usize = RACE_SAMPLES * 9 / 10;

/// The times the latest fetches of a block took, and the delay chosen
/// from them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) struct Times {
    latest: [u64; RACE_SAMPLES],
    /// Where the next goes.
    at: usize,
    /// Whether as many were taken as are kept.
    full: bool,
    delay: u64,
}

impl Times {
    pub(super) const fn new() -> Times {
        Times {
            latest: [0; RACE_SAMPLES],
            at: 0,
            full: false,
            delay: RACE_FIRST_NS,
        }
    }

    /// How long a fetch runs before it is asked a second time.
    pub(super) const fn delay(&self) -> u64 {
        self.delay
    }

    /// A fetch brought its block in `took` nanoseconds.
    pub(super) fn record(&mut self, took: u64) {
        self.latest[self.at] = took;
        self.at = (self.at + 1) % RACE_SAMPLES;
        self.full |= self.at == 0;
        if self.full {
            let mut sorted = self.latest;
            let (_, nth, _) = sorted.select_nth_unstable(NINE_IN_TEN);
            self.delay = *nth;
        }
    }
}

impl Fills {
    /// When the block longest in flight that was asked for once will
    /// have run for the delay, on the backend's clock: the fills are to
    /// be polled then, if not sooner, for it to be asked a second time.
    /// `None` if no block is to be: none is in flight asked for once, or
    /// as many second requests are in flight as the fills are planned
    /// for.
    #[must_use]
    pub fn race_due_ns(&self) -> Option<u64> {
        let oldest = self.slots.get(self.young.0 as usize)?.legs[0]?;
        let due = oldest.since.saturating_add(self.times.delay());
        (self.extras < self.sizes.races).then_some(due)
    }

    /// Ask a second time for each block that has been in flight for the
    /// delay, the one longest in flight first, while fewer second
    /// requests are in flight than the fills are planned for.
    pub(super) fn race<IO: Io, P: Placement>(&mut self, on: &mut Parts<'_, IO, P>) {
        let now = on.io.now_ns();
        while let Some(due) = self.race_due_ns() {
            // The others were sent later.
            if now < due {
                break;
            }
            let at = self.young.0 as usize;
            if self.send(on, at, 1).is_ok() {
                self.extras += 1;
                self.counts.races += 1;
            }
            // Asked a second time, or not to be: the path has left the
            // version, the cache's store has no chunk for it, or the
            // origin's store takes no request now. A block is tried
            // once, so that none is due at every poll.
            self.unage(at);
        }
    }

    /// The block in slot `at` is in flight, asked for once: it is the
    /// latest of those that may be asked a second time.
    pub(super) fn age(&mut self, at: usize) {
        let last = self.young.1;
        match last {
            NONE => self.young.0 = at as u32,
            _ => self.slots[last as usize].next = at as u32,
        }
        self.young.1 = at as u32;
        let slot = &mut self.slots[at];
        (slot.young, slot.before, slot.next) = (true, last, NONE);
    }

    /// The block in slot `at` is not asked a second time, or not again:
    /// it leaves those that may be.
    pub(super) fn unage(&mut self, at: usize) {
        let slot = &mut self.slots[at];
        let (before, next) = (slot.before, slot.next);
        (slot.young, slot.before, slot.next) = (false, NONE, NONE);
        match before {
            NONE => self.young.0 = next,
            _ => self.slots[before as usize].next = next,
        }
        match next {
            NONE => self.young.1 = before,
            _ => self.slots[next as usize].before = before,
        }
    }
}

#[cfg(test)]
#[path = "race_tests.rs"]
mod tests;
