// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Claims: for each block being fetched, the one fetch and the requests
//! that wait for it; and the same for a fetch that is of no block.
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
//!
//! A fetch that is of no block, the first sight of a path, is claimed
//! without a key ([`Claims::open`]). Whoever started it keeps its handle,
//! and the requests that need what it learns wait by that
//! ([`Claims::join`]). They are answered like the rest, in the same
//! order. How claims end is in `answers`.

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
    /// The object is no longer the version asked for: the origin
    /// refused the fetch's precondition (412), or the cache learned
    /// another version while the fetch ran. The request starts over.
    Changed,
    /// The origin's answer was not the block: short, of another range,
    /// or of bytes its checksum does not match.
    Body,
    /// No answer came: the connection failed, or the fetch was given up.
    Transport,
    /// The cache's store did not take it. It had no chunk to fetch
    /// into when the fetch's turn came; or the origin answered well and
    /// the store did not keep the answer: it is stopping, has no room
    /// for one more, or the object is none it can keep.
    Unkept,
}

/// How a fetch ended, for each request that waited for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Outcome {
    /// It ended well: the block is in the store, or the path is known
    /// there.
    Filled,
    /// It did not, and why.
    Failed(Failure),
}

/// One fetch that requests wait for: of a block, or of no block.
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

/// Why a request was given no place to wait.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClaimError {
    /// As many fetches run, or have answers still to be taken, as the
    /// table holds.
    Claims,
    /// As many requests wait as the table holds.
    Waiters,
    /// No block of that number: it is past the most an object has.
    Block,
    /// The claim names no fetch that is running: it ended, or never was.
    Ended,
}

/// What a claim is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) enum State {
    Free,
    /// Its fetch is running.
    Fetching,
    /// The fetch ended so: its waiters have answers to be taken.
    Ended(Outcome),
}

#[derive(Clone, Copy, Debug, Hash)]
pub(super) struct ClaimSlot {
    pub(super) state: State,
    /// The key of the block; 0 for a claim on no block, and for one
    /// that is free or has ended.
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

/// The fetches that run, of blocks and of no block, and who waits for
/// each.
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
    /// Room for `claims` fetches at once and `waiters` requests waiting,
    /// each at least one. `seed` spreads the keys.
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

    /// Fetches that are running, of blocks and of no block.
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
    /// A claim on no block is never found here.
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

    /// Whether `claim` is a fetch that is running.
    pub(super) fn running(&self, claim: Claim) -> bool {
        let fetching = |slot: &ClaimSlot| slot.state == State::Fetching;
        self.live(claim).is_some_and(fetching)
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
        Ok(match self.index.get(key) {
            Some(held) => {
                let (claim, waiter) = self.seat(held, tag)?;
                Claimed::Wait(claim, waiter)
            }
            None => {
                let (claim, waiter) = self.start(key, tag)?;
                Claimed::Fetch(claim, waiter)
            }
        })
    }

    /// A claim on something the table keeps no key for (a path being
    /// learned): the caller fetches, says how that ended with
    /// [`Claims::end`], and waits for it like any other. The claim is
    /// found again only by its handle: [`Claims::join`] waits for it.
    ///
    /// Refused as [`Claims::claim`] refuses the first request for a
    /// block, with nothing taken: [`ClaimError::Waiters`] when no
    /// request can wait, else [`ClaimError::Claims`] when no claim is
    /// free.
    pub fn open(&mut self, tag: u64) -> Result<(Claim, Waiter), ClaimError> {
        self.start(0, tag)
    }

    /// One more request, which the caller numbers `tag`, waits for
    /// `claim`, which is being fetched: behind those that wait already,
    /// and answered as they are.
    ///
    /// [`ClaimError::Ended`] if `claim` is no fetch that is running,
    /// whether or not a request could wait; else
    /// [`ClaimError::Waiters`] if none can. Nothing is taken either way.
    pub fn join(&mut self, claim: Claim, tag: u64) -> Result<Waiter, ClaimError> {
        if !self.running(claim) {
            return Err(ClaimError::Ended);
        }
        let (_, waiter) = self.seat(claim.slot, tag)?;
        Ok(waiter)
    }

    /// A free claim starts its fetch, of the block of `key` or, with 0,
    /// of no block; the request `tag` is the first to wait for it.
    fn start(&mut self, key: u64, tag: u64) -> Result<(Claim, Waiter), ClaimError> {
        // A request that cannot wait starts no fetch.
        if self.free.1 == NONE {
            return Err(ClaimError::Waiters);
        }
        let c = self.free.0;
        let Some(claim) = self.claims.get_mut(c as usize) else {
            return Err(ClaimError::Claims);
        };
        self.free.0 = claim.next;
        (claim.state, claim.key, claim.next) = (State::Fetching, key, NONE);
        // The table of keys holds blocks only: 0 is no key there.
        if key != 0 {
            self.index.put(key, c);
        }
        self.fetching += 1;
        self.seat(c, tag)
    }

    /// The request `tag` waits for claim `c`, behind the last that does.
    fn seat(&mut self, c: u32, tag: u64) -> Result<(Claim, Waiter), ClaimError> {
        let w = self.free.1;
        let (Some(claim), Some(waiter)) = (
            self.claims.get_mut(c as usize),
            self.waiters.get_mut(w as usize),
        ) else {
            return Err(ClaimError::Waiters);
        };
        self.free.1 = waiter.next;
        (waiter.tag, waiter.claim) = (tag, c);
        (waiter.before, waiter.next) = (claim.last, NONE);
        let place = Waiter {
            slot: w,
            generation: waiter.generation,
        };
        let handle = Claim {
            slot: c,
            generation: claim.generation,
        };
        let behind = core::mem::replace(&mut claim.last, w);
        claim.waiting += 1;
        match behind {
            NONE => claim.first = w,
            last => self.waiters[last as usize].next = w,
        }
        self.waiting += 1;
        Ok((handle, place))
    }
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
