// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The counts a cache's fills are planned with.

use crate::store::KEY_MOST;

/// The counts [`Fills`](super::Fills) are planned with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FillSizes {
    pub(crate) fills: u32,
    /// Fetches that wait for one in flight to end; 0 for none.
    pub(crate) room: u32,
    /// Second fetches of slow ones in flight at once; 0 for none.
    pub(crate) races: u32,
    pub(crate) waiters: u32,
    pub(crate) key_max: u32,
    pub(crate) attempts: u32,
    /// How long a fetch may take; 0 for as long as the origin's store
    /// lets it.
    pub(crate) within_ns: u64,
    pub(crate) token_base: u64,
    pub(crate) seed: u64,
}

impl FillSizes {
    /// `fills` fetches in flight at once, and `waiters` requests waiting
    /// for them, each at least one. No fetch waits for another to end,
    /// and none is raced. Keys of up to [`KEY_MOST`] bytes; a fetch is
    /// sent as often as the origin's store is configured to send a
    /// request, and has no deadline of its own.
    #[must_use]
    pub const fn new(fills: u32, waiters: u32) -> FillSizes {
        FillSizes {
            fills,
            room: 0,
            races: 0,
            waiters,
            key_max: KEY_MOST,
            attempts: u32::MAX,
            within_ns: 0,
            token_base: 0,
            seed: 0,
        }
    }

    /// A waiting room of `room` fetches: one that would be in flight
    /// beside as many as the fills allow waits there, and starts when
    /// one of those has ended, in the order they came. With the room
    /// full, a request that needs one more is refused.
    #[must_use]
    pub const fn with_room(mut self, room: u32) -> FillSizes {
        self.room = room;
        self
    }

    /// Race a slow fetch of a block: one that has run longer than nine
    /// in ten of the latest fetches took is asked of the origin a second
    /// time, and the first of the two to end well is the block. `races`
    /// second fetches are in flight at once at most, beside the fetches
    /// the fills allow.
    #[must_use]
    pub const fn with_races(mut self, races: u32) -> FillSizes {
        self.races = races;
        self
    }

    /// The longest key a fetch is of: the store's, so that every path
    /// the store may know can be fetched. The fills keep the key of each
    /// fetch in flight, `fills * key_max` bytes in all. The origin's
    /// store has a bound of its own on a key as it is sent, and refuses
    /// a fetch of one past it.
    #[must_use]
    pub const fn with_key_max(mut self, key_max: u32) -> FillSizes {
        self.key_max = key_max;
        self
    }

    /// Requests the origin is sent for one fetch at most, the first
    /// counted: its store retries what is worth it within that. Never
    /// more than the store's own configuration allows.
    #[must_use]
    pub const fn with_attempts(mut self, attempts: u32) -> FillSizes {
        self.attempts = attempts;
        self
    }

    /// How long each request to the origin may take, on the backend's
    /// clock, from when it is sent: past it the origin's store sends it
    /// no more and gives up the one in flight. A fetch that waited its
    /// turn is timed from its turn, and the second request of a raced
    /// one from its own start. 0 for no deadline.
    #[must_use]
    pub const fn with_within_ns(mut self, within_ns: u64) -> FillSizes {
        self.within_ns = within_ns;
        self
    }

    /// Where the tokens begin that the fills give the origin's store:
    /// [`FillSizes::tokens`] of them, which nothing else that uses the
    /// same store may give it.
    #[must_use]
    pub const fn with_token_base(mut self, base: u64) -> FillSizes {
        self.token_base = base;
        self
    }

    /// What spreads the claims' keys.
    #[must_use]
    pub const fn with_seed(mut self, seed: u64) -> FillSizes {
        self.seed = seed;
        self
    }

    /// Fetches in flight at once, the second fetches of slow ones not
    /// counted.
    #[must_use]
    pub const fn fills(&self) -> u32 {
        self.fills
    }

    /// Requests the fills have at the origins' stores at once at most,
    /// and chunks of the cache's store they hold: a store of an origin
    /// takes that many requests, if every fetch may be of that origin.
    #[must_use]
    pub const fn requests(&self) -> u32 {
        self.fills.saturating_add(self.races)
    }

    /// Places in the table of fetches: in flight, waiting, and those a
    /// second fetch outlives.
    pub(crate) const fn slots(&self) -> u32 {
        self.requests().saturating_add(self.room)
    }

    /// The first token the fills give the origins' stores.
    #[must_use]
    pub const fn token_base(&self) -> u64 {
        self.token_base
    }

    /// How many tokens the fills give the origins' stores, from
    /// [`FillSizes::token_base`]: two a place in their table, one for a
    /// fetch and one for its second.
    #[must_use]
    pub const fn tokens(&self) -> u64 {
        self.slots() as u64 * 2
    }
}
