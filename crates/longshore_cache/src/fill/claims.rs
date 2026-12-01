// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Claims: for each block being fetched, the one fetch and the requests
//! that wait for it.
//!
//! The first request that needs a block no tier holds claims it: it is
//! told to fetch. Every request that needs the block while that fetch
//! runs waits on the claim. When the fetch ends, each of them is
//! answered once, in the order it came, with how it ended; and the
//! block is no longer claimed, so that the next request that finds it
//! missing starts a new fetch.
//!
//! A request is known here by a number its caller chooses. One that goes
//! away while it waits, its connection closed, leaves and is never
//! answered; the fetch goes on for the others, and for the block.

use super::keys::Keys;
use crate::store::key::block_key;
use crate::store::{Version, BLOCKS_MOST};

/// No slot: the end of a list.
pub(super) const NONE: u32 = u32::MAX;

/// Why a fetch gave no block.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Failure {
    /// The origin answered with this status, which is no success.
    Origin(u16),
    /// The origin's answer was not the block: short, of another range,
    /// or of bytes its checksum does not match.
    Body,
    /// No answer came: the connection failed, or the fetch was given up.
    Transport,
}

/// How a fetch ended, for each request that waited for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Outcome {
    /// The block is in the store.
    Filled,
    /// It is not, and why.
    Failed(Failure),
}

/// The fetch of one block that requests wait for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Claim {
    pub(super) slot: u32,
    pub(super) generation: u32,
}

/// One request's place among those that wait for a claim.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Waiter {
    pub(super) slot: u32,
    pub(super) generation: u32,
}

/// What a request that needs a block is told.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Claimed {
    /// Nobody is fetching the block: the caller does, and says how it
    /// ended with [`Claims::end`]. It waits for that like any other.
    Fetch(Claim, Waiter),
    /// The block is being fetched: the caller waits for the answer.
    Wait(Claim, Waiter),
}

/// Why a block was not claimed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClaimError {
    /// As many blocks are being fetched, or have answers still to be
    /// taken, as the table holds.
    Claims,
    /// As many requests wait as the table holds.
    Waiters,
    /// No block of that number: it is past the most an object has.
    Block,
}

/// What a claim is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) enum State {
    Free,
    /// Its block is being fetched.
    Fetching,
    /// The fetch ended so: its waiters have answers to be taken.
    Ended(Outcome),
}

#[derive(Clone, Copy, Debug, Hash)]
pub(super) struct ClaimSlot {
    pub(super) state: State,
    /// The key of the block; 0 for a claim that is free or has ended.
    pub(super) key: u64,
    /// Those that wait, first come first: the first and the last.
    pub(super) first: u32,
    pub(super) last: u32,
    pub(super) waiting: u32,
    pub(super) generation: u32,
    /// The next of the free claims, or of those that ended.
    pub(super) next: u32,
}

#[derive(Clone, Copy, Debug, Hash)]
pub(super) struct WaiterSlot {
    /// The request, as its caller numbers it.
    pub(super) tag: u64,
    /// The claim it waits for; [`NONE`] for a waiter that is free.
    pub(super) claim: u32,
    pub(super) before: u32,
    /// The one behind it, or the next of the free waiters.
    pub(super) next: u32,
    pub(super) generation: u32,
}

/// The blocks being fetched, and who waits for each.
pub struct Claims {
    pub(super) claims: Box<[ClaimSlot]>,
    pub(super) waiters: Box<[WaiterSlot]>,
    /// The claim on each block that is being fetched, by its key.
    pub(super) index: Keys,
    /// The first of the free claims, and of the free waiters.
    pub(super) free: (u32, u32),
    /// The claims that ended and have answers to be taken, in the order
    /// they ended: the first and the last.
    pub(super) ended: (u32, u32),
    pub(super) fetching: u32,
    pub(super) waiting: u32,
}

impl Claims {
    /// Room for `claims` blocks fetched at once and `waiters` requests
    /// waiting, each at least one. `seed` spreads the keys.
    #[must_use]
    pub fn new(claims: u32, waiters: u32, seed: u64) -> Claims {
        let (claims, waiters) = (claims.clamp(1, NONE - 1), waiters.clamp(1, NONE - 1));
        let after = |at: u32, of: u32| if at + 1 < of { at + 1 } else { NONE };
        let claim = |at| ClaimSlot {
            state: State::Free,
            key: 0,
            first: NONE,
            last: NONE,
            waiting: 0,
            generation: 0,
            next: after(at, claims),
        };
        let waiter = |at| WaiterSlot {
            tag: 0,
            claim: NONE,
            before: NONE,
            next: after(at, waiters),
            generation: 0,
        };
        Claims {
            claims: (0..claims).map(claim).collect(),
            waiters: (0..waiters).map(waiter).collect(),
            index: Keys::new(claims, seed),
            free: (0, 0),
            ended: (NONE, NONE),
            fetching: 0,
            waiting: 0,
        }
    }

    /// Blocks being fetched.
    #[must_use]
    pub const fn fetching(&self) -> u32 {
        self.fetching
    }

    /// Requests that wait, for a fetch or for their answer to be taken.
    #[must_use]
    pub const fn waiting(&self) -> u32 {
        self.waiting
    }

    /// Whether nothing is being fetched and no answer waits to be taken.
    #[must_use]
    pub const fn at_rest(&self) -> bool {
        self.fetching == 0 && self.ended.0 == NONE
    }

    /// The claim on block `block` of `version`, if it is being fetched.
    #[must_use]
    pub fn claimed(&self, version: Version, block: u32) -> Option<Claim> {
        if u64::from(block) >= BLOCKS_MOST {
            return None;
        }
        let slot = self.index.get(block_key(version, block))?;
        let generation = self.claims.get(slot as usize)?.generation;
        Some(Claim { slot, generation })
    }

    /// Requests that wait for `claim`: none for one that is no more.
    #[must_use]
    pub fn waiters_of(&self, claim: Claim) -> u32 {
        self.live(claim).map_or(0, |slot| slot.waiting)
    }

    /// The slot of `claim`, if the claim is the one the slot holds.
    fn live(&self, claim: Claim) -> Option<&ClaimSlot> {
        let slot = self.claims.get(claim.slot as usize)?;
        (slot.state != State::Free && slot.generation == claim.generation).then_some(slot)
    }

    /// A request, which the caller numbers `tag`, needs block `block` of
    /// `version`, and no tier holds it.
    ///
    /// The first to say so is told to fetch the block; whoever says so
    /// while that fetch runs waits. Either way the request is answered
    /// when the fetch ends, by [`Claims::next_answer`], unless it leaves
    /// before.
    pub fn claim(&mut self, version: Version, block: u32, tag: u64) -> Result<Claimed, ClaimError> {
        if u64::from(block) >= BLOCKS_MOST {
            return Err(ClaimError::Block);
        }
        let key = block_key(version, block);
        let w = self.free.1;
        if w == NONE {
            return Err(ClaimError::Waiters);
        }
        let (c, first) = match self.index.get(key) {
            Some(held) => (held, false),
            None => (self.free.0, true),
        };
        let Some(claim) = self.claims.get_mut(c as usize) else {
            return Err(ClaimError::Claims);
        };
        if first {
            self.free.0 = claim.next;
            (claim.state, claim.key, claim.next) = (State::Fetching, key, NONE);
            self.index.put(key, c);
            self.fetching += 1;
        }
        // Behind the last that waits.
        let waiter = &mut self.waiters[w as usize];
        self.free.1 = waiter.next;
        (waiter.tag, waiter.claim) = (tag, c);
        (waiter.before, waiter.next) = (claim.last, NONE);
        let place = Waiter {
            slot: w,
            generation: waiter.generation,
        };
        match claim.last {
            NONE => claim.first = w,
            last => self.waiters[last as usize].next = w,
        }
        (claim.last, claim.waiting) = (w, claim.waiting + 1);
        self.waiting += 1;
        let handle = Claim {
            slot: c,
            generation: claim.generation,
        };
        Ok(if first {
            Claimed::Fetch(handle, place)
        } else {
            Claimed::Wait(handle, place)
        })
    }

    /// The fetch of `claim` ended with `outcome`: each request that
    /// waits for it has that answer to be taken, and the block is not
    /// claimed any more. `false`, and nothing changed, if `claim` is not
    /// a fetch that is running.
    pub fn end(&mut self, claim: Claim, outcome: Outcome) -> bool {
        let fetching = |slot: &ClaimSlot| slot.state == State::Fetching;
        if !self.live(claim).is_some_and(fetching) {
            return false;
        }
        let c = claim.slot;
        let key = core::mem::take(&mut self.claims[c as usize].key);
        self.index.take(key);
        self.fetching -= 1;
        let slot = &mut self.claims[c as usize];
        if slot.waiting == 0 {
            self.release(c);
            return true;
        }
        (slot.state, slot.next) = (State::Ended(outcome), NONE);
        match self.ended.1 {
            NONE => self.ended = (c, c),
            last => {
                self.claims[last as usize].next = c;
                self.ended.1 = c;
            }
        }
        true
    }

    /// The next answer: the request, as its caller numbers it, and how
    /// the fetch it waited for ended. Claims in the order they ended,
    /// and of each claim the requests in the order they came. `None`
    /// when every answer is taken.
    pub fn next_answer(&mut self) -> Option<(u64, Outcome)> {
        // A claim whose last waiter left has none: it is passed.
        for _ in 0..self.claims.len() {
            let c = self.ended.0;
            let slot = self.claims.get(c as usize)?;
            let (State::Ended(outcome), w) = (slot.state, slot.first) else {
                return None;
            };
            if w == NONE {
                self.pass(c);
                continue;
            }
            let tag = self.waiters[w as usize].tag;
            self.unlink(w);
            // With its last answer taken the claim's place is free.
            if self.claims[c as usize].first == NONE {
                self.pass(c);
            }
            return Some((tag, outcome));
        }
        None
    }

    /// Claim `c`, the first of those that ended, has no answer left to
    /// give: it leaves their list, and is free.
    fn pass(&mut self, c: u32) {
        self.ended.0 = self.claims[c as usize].next;
        if self.ended.0 == NONE {
            self.ended.1 = NONE;
        }
        self.release(c);
    }

    /// The request at `waiter` waits no more: it is not answered. The
    /// fetch it waited for goes on. `false`, and nothing changed, if
    /// `waiter` is not a request that waits.
    pub fn leave(&mut self, waiter: Waiter) -> bool {
        let waits = |slot: &&WaiterSlot| slot.claim != NONE && slot.generation == waiter.generation;
        if self
            .waiters
            .get(waiter.slot as usize)
            .filter(waits)
            .is_none()
        {
            return false;
        }
        self.unlink(waiter.slot);
        true
    }

    /// Take waiter `w` out of the list of its claim: its slot is free.
    fn unlink(&mut self, w: u32) {
        let WaiterSlot {
            claim: c,
            before,
            next,
            ..
        } = self.waiters[w as usize];
        match before {
            NONE => self.claims[c as usize].first = next,
            before => self.waiters[before as usize].next = next,
        }
        match next {
            NONE => self.claims[c as usize].last = before,
            next => self.waiters[next as usize].before = before,
        }
        self.claims[c as usize].waiting -= 1;
        self.waiting -= 1;
        let slot = &mut self.waiters[w as usize];
        (slot.claim, slot.before, slot.next) = (NONE, NONE, self.free.1);
        slot.generation = slot.generation.wrapping_add(1);
        self.free.1 = w;
    }

    /// Claim `c`, which nobody waits for and which is in no list, is
    /// free.
    fn release(&mut self, c: u32) {
        let slot = &mut self.claims[c as usize];
        (slot.state, slot.key) = (State::Free, 0);
        (slot.first, slot.last, slot.next) = (NONE, NONE, self.free.0);
        slot.generation = slot.generation.wrapping_add(1);
        self.free.0 = c;
    }
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
