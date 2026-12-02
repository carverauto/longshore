// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! How claims end: a fetch that ended has an answer for each request
//! that waited for it, taken one at a time; and a request that goes away
//! before its answer leaves.

use super::claims::{Claim, Claims, Outcome, State, Waiter, WaiterSlot, NONE};

impl Claims {
    /// The fetch of `claim` ended with `outcome`: each request that
    /// waits for it has that answer to be taken, and the block is not
    /// claimed any more. `false`, and nothing changed, if `claim` is not
    /// a fetch that is running.
    pub fn end(&mut self, claim: Claim, outcome: Outcome) -> bool {
        if !self.running(claim) {
            return false;
        }
        let c = claim.slot;
        // A claim on no block has no key, and the table of keys none of it.
        let key = core::mem::take(&mut self.claims[c as usize].key);
        if key != 0 {
            self.index.take(key);
        }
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
