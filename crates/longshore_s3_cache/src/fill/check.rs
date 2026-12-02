// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The claims' own check of their books: every claim is in exactly one
//! state and one list, every request that waits is in the list of one
//! claim, and the table of keys names the claims that are fetching a
//! block and no others.

use super::claims::{ClaimSlot, Claims, State, NONE};
use crate::Broken;

pub(crate) const CLAIM: &str = "a claim is in no state, or in the wrong list for its state";
pub(crate) const KEYS: &str = "the table of keys does not name the claims that fetch a block";
pub(crate) const WAITERS: &str = "a claim's waiters are not those that wait for it";
pub(crate) const FREE: &str = "the free claims or waiters are not those that are in no use";
pub(crate) const COUNTS: &str = "the counts of claims and waiters are not those of the tables";

impl Claims {
    /// Whether the books agree. Meant for tests: it walks every list.
    pub fn audit(&self) -> Result<(), Broken> {
        match self.broken() {
            Some(what) => Err(Broken::new(what)),
            None => Ok(()),
        }
    }

    fn broken(&self) -> Option<&'static str> {
        // Of the claims that are fetching, those that fetch a block.
        let (mut fetching, mut blocks, mut waiting) = (0, 0, 0);
        for (c, claim) in self.claims.iter().enumerate() {
            let listed = self.walk(c as u32, claim)?;
            if listed != claim.waiting {
                return Some(WAITERS);
            }
            waiting += listed;
            let keyed = claim.key != 0;
            match claim.state {
                State::Free if keyed || listed != 0 => return Some(CLAIM),
                State::Ended(_) if keyed => return Some(CLAIM),
                // A claim on no block is fetching with no key; one on a
                // block is found by its key.
                State::Fetching => {
                    if keyed && self.index.get(claim.key) != Some(c as u32) {
                        return Some(KEYS);
                    }
                    (fetching, blocks) = (fetching + 1, blocks + u32::from(keyed));
                }
                State::Free | State::Ended(_) => {}
            }
        }
        if (fetching, waiting) != (self.fetching, self.waiting) {
            return Some(COUNTS);
        }
        self.keys_broken(blocks)
            .or_else(|| self.ended_broken())
            .or_else(|| self.free_broken())
    }

    /// How many wait for claim `c`, by its list. `None` if the list is
    /// broken: the caller reports that as a count that does not match.
    fn walk(&self, c: u32, claim: &ClaimSlot) -> Option<u32> {
        let (mut at, mut before, mut listed) = (claim.first, NONE, 0);
        // No list is longer than the table.
        for _ in 0..=self.waiters.len() {
            let Some(waiter) = self.waiters.get(at as usize) else {
                break;
            };
            if waiter.claim != c || waiter.before != before {
                return Some(u32::MAX);
            }
            (before, at, listed) = (at, waiter.next, listed + 1);
        }
        Some(if at == NONE && before == claim.last {
            listed
        } else {
            u32::MAX
        })
    }

    /// Each key names a claim that is fetching its block, and there are
    /// as many keys as the `blocks` claims that fetch one.
    fn keys_broken(&self, blocks: u32) -> Option<&'static str> {
        let mut named = 0;
        for (at, key) in self.index.keys.iter().enumerate() {
            let slot = self.index.slots[at];
            if *key == 0 {
                if slot != NONE {
                    return Some(KEYS);
                }
                continue;
            }
            named += 1;
            let mine = |claim: &ClaimSlot| claim.state == State::Fetching && claim.key == *key;
            if !self.claims.get(slot as usize).is_some_and(mine) {
                return Some(KEYS);
            }
        }
        (named != blocks).then_some(KEYS)
    }

    /// The claims that ended are those in the list of the ended, each
    /// once, the last of them last.
    fn ended_broken(&self) -> Option<&'static str> {
        let ended = |claim: &&ClaimSlot| matches!(claim.state, State::Ended(_));
        let all = self.claims.iter().filter(ended).count();
        let (mut at, mut last, mut listed) = (self.ended.0, NONE, 0);
        for _ in 0..=self.claims.len() {
            let Some(claim) = self.claims.get(at as usize) else {
                break;
            };
            if !ended(&claim) {
                return Some(CLAIM);
            }
            (last, at, listed) = (at, claim.next, listed + 1);
        }
        (at != NONE || last != self.ended.1 || listed != all).then_some(CLAIM)
    }

    fn free_broken(&self) -> Option<&'static str> {
        let free = self.claims.iter().filter(|c| c.state == State::Free);
        let (mut at, mut listed) = (self.free.0, 0);
        for _ in 0..=self.claims.len() {
            let Some(claim) = self.claims.get(at as usize) else {
                break;
            };
            if claim.state != State::Free {
                return Some(FREE);
            }
            (at, listed) = (claim.next, listed + 1);
        }
        if at != NONE || listed != free.count() {
            return Some(FREE);
        }
        let idle = self.waiters.iter().filter(|w| w.claim == NONE);
        let (mut w, mut unused) = (self.free.1, 0);
        for _ in 0..=self.waiters.len() {
            let Some(waiter) = self.waiters.get(w as usize) else {
                break;
            };
            if waiter.claim != NONE {
                return Some(FREE);
            }
            (w, unused) = (waiter.next, unused + 1);
        }
        (w != NONE || unused != idle.count()).then_some(FREE)
    }
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
