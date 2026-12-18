// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the fills goes into a model checker's digest: everything that
//! can change what they do next.
//!
//! Every field of every part is named, so that a new one cannot be left
//! out without a decision.

use super::claims::{Claims, WaiterSlot, NONE};
use super::fills::{Fills, Kind, Slot, Stage};
use super::keys::Keys;
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::BufId;

impl Fills {
    /// The bytes the fills will read again, as buffer, start and end:
    /// the whole of each chunk a request in flight lands in, whatever of
    /// it has come so far. A digest of the simulator leaves the chunks of
    /// the cache's store out ([`Store::dead_buffers`]) and takes these
    /// beside the store's own.
    ///
    /// [`Store::dead_buffers`]: crate::store::Store::dead_buffers
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn live_spans(&self, block: u32) -> impl Iterator<Item = (BufId, u32, u32)> + '_ {
        self.held().map(move |chunk| (chunk.buf(), 0, block))
    }
}

impl Digest for Fills {
    fn digest(&self, d: &mut Digester) {
        let Fills {
            // Fixed when the fills are built.
            sizes: _,
            claims,
            slots,
            // With the slots, each key of the length its slot says.
            keys: _,
            free,
            room,
            young,
            flying,
            queued,
            extras,
            times,
            // Counts for the program; the fills never read them.
            counts: _,
        } = self;
        claims.digest(d);
        for (at, slot) in slots.iter().enumerate() {
            slot.digest(d);
            // Of each slot's room for a key, the key: what lies behind
            // it is of a fetch the slot held before.
            if slot.stage != Stage::Free {
                d.add(&self.path(at).key());
            }
        }
        d.add(&(free, room, young));
        d.add(&(flying, queued, extras));
        d.add(&times);
    }
}

impl Digest for Slot {
    fn digest(&self, d: &mut Digester) {
        let Slot {
            stage,
            claim,
            kind,
            legs,
            young,
            spoiled,
            origin,
            key_len,
            before,
            next,
        } = self;
        d.add(&stage);
        if *stage == Stage::Free {
            // A free slot is a link of the free list: what else it holds
            // is of the fetch it held before.
            d.add(&next);
            return;
        }
        d.add(&(claim, legs, young, spoiled, origin, key_len, before, next));
        match kind {
            Kind::Block {
                version,
                block,
                asked,
            } => d.add(&(version, block, asked)),
            Kind::Sight => d.add(&0u8),
            Kind::Confirm { version } => d.add(&(1u8, version)),
        }
    }
}

impl Digest for Claims {
    fn digest(&self, d: &mut Digester) {
        let Claims {
            claims,
            waiters,
            index,
            free,
            ended,
            fetching,
            waiting,
        } = self;
        d.add(&claims);
        for waiter in waiters.iter() {
            waiter.digest(d);
        }
        index.digest(d);
        d.add(&(free, ended, fetching, waiting));
    }
}

impl Digest for WaiterSlot {
    fn digest(&self, d: &mut Digester) {
        let WaiterSlot {
            tag,
            claim,
            before,
            next,
            generation,
        } = self;
        d.add(&(claim, next, generation));
        // A free waiter is a link of the free list: the request and the
        // place it last held are history.
        if *claim != NONE {
            d.add(&(tag, before));
        }
    }
}

impl Digest for Keys {
    fn digest(&self, d: &mut Digester) {
        let Keys {
            keys,
            slots,
            // Fixed when the table is built.
            mask: _,
            seed: _,
        } = self;
        d.add(&keys);
        d.add(&slots);
    }
}

#[cfg(test)]
#[path = "digest_tests.rs"]
mod tests;
