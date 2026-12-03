// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Block keys to claims: a table of fixed size, by open addressing with
//! linear probing. It has twice the slots there are claims, so a probe
//! ends at an empty one.

use super::claims::NONE;

/// The claim on each block that is being fetched, by the block's key.
pub(super) struct Keys {
    /// A block's key is never 0: 0 is a slot that holds none.
    pub(super) keys: Box<[u64]>,
    pub(super) slots: Box<[u32]>,
    pub(super) mask: usize,
    pub(super) seed: u64,
}

impl Keys {
    /// Room for `claims` keys. `seed` spreads them.
    pub(super) fn new(claims: u32, seed: u64) -> Keys {
        let slots = (claims as usize * 2).next_power_of_two().max(8);
        Keys {
            keys: vec![0; slots].into_boxed_slice(),
            slots: vec![NONE; slots].into_boxed_slice(),
            mask: slots - 1,
            seed,
        }
    }

    /// Where the probe for `key` starts.
    pub(super) fn home(&self, key: u64) -> usize {
        let mixed = (key ^ self.seed).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (mixed ^ (mixed >> 32)) as usize & self.mask
    }

    /// The slot that holds `key`, or the empty one its probe ends at.
    fn probe(&self, key: u64) -> usize {
        let mut at = self.home(key);
        // One pass at most: whatever the table holds, a probe ends.
        for _ in 0..self.mask {
            if self.keys[at] == 0 || self.keys[at] == key {
                break;
            }
            at = (at + 1) & self.mask;
        }
        at
    }

    /// The claim on the block of `key`.
    pub(super) fn get(&self, key: u64) -> Option<u32> {
        let at = self.probe(key);
        (self.keys[at] == key).then_some(self.slots[at])
    }

    /// The block of `key`, which is in no slot, is claimed by `claim`.
    pub(super) fn put(&mut self, key: u64, claim: u32) {
        let at = self.probe(key);
        (self.keys[at], self.slots[at]) = (key, claim);
    }

    /// Take `key` out, and close the gap: each entry behind it that the
    /// gap would cut off from where its probe starts moves up into it.
    pub(super) fn take(&mut self, key: u64) {
        let mut hole = self.probe(key);
        if self.keys[hole] != key {
            return;
        }
        (self.keys[hole], self.slots[hole]) = (0, NONE);
        let mut at = hole;
        // No run of entries is longer than the table.
        for _ in 0..=self.mask {
            at = (at + 1) & self.mask;
            if self.keys[at] == 0 {
                break;
            }
            let home = self.home(self.keys[at]);
            // Whether `home` lies cyclically in `(hole, at]`: then the
            // entry is still reachable, and stays.
            let reachable =
                (at.wrapping_sub(home) & self.mask) < (at.wrapping_sub(hole) & self.mask);
            if !reachable {
                (self.keys[hole], self.slots[hole]) = (self.keys[at], self.slots[at]);
                (self.keys[at], self.slots[at]) = (0, NONE);
                hole = at;
            }
        }
    }
}
