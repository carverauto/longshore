// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of a cache goes into a model checker's digest. Only with the `sim`
//! feature.

use crate::cache::Cache;
use crate::conn::State;
use longshore_common::io::BufId;
use longshore_common::sim::digest::{Digest, Digester};

impl Cache {
    /// Every buffer of the cache. A digest of the simulator leaves them
    /// all out, and takes [`Cache::live_spans`] in their place: behind a
    /// head being read and behind an answer being sent lie bytes of
    /// earlier requests that the cache never reads again, which would tell
    /// apart two caches that behave alike.
    pub fn dead_buffers(&self) -> impl Iterator<Item = BufId> + '_ {
        (0..self.conns.len()).flat_map(|i| [self.rx(i), self.tx(i)])
    }

    /// The bytes the cache will read again, as buffer, start and end: the
    /// part of a head received so far, the part of an answer not sent
    /// yet, and what of the next request waits behind one being answered.
    pub fn live_spans(&self) -> impl Iterator<Item = (BufId, u32, u32)> + '_ {
        self.conns
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match c.state {
                State::Free | State::Accepting | State::Closing => None,
                State::Head { have } => Some([(self.rx(i), 0, have), (self.tx(i), 0, 0)]),
                State::Answer { off, len } => {
                    Some([(self.rx(i), 0, c.ahead), (self.tx(i), off, len)])
                }
            })
            .flatten()
    }
}

/// Everything that can change what the cache does next. Every field is
/// named, so that a new one cannot be left out without a decision.
impl Digest for Cache {
    fn digest(&self, d: &mut Digester) {
        let Cache {
            // Fixed when the cache is built.
            cfg: _,
            small_first: _,
            conns,
            listener,
            stop,
            stopping,
            told,
            // Counts for the program; the cache never reads them.
            counts: _,
            // Holds nothing.
            not_shared: _,
        } = self;
        d.add(&conns);
        d.add(&listener);
        // A stop asked for and not yet seen changes the next poll.
        d.add(&stop.as_ref().map(|s| s.asked()));
        d.add(&stopping);
        d.add(&told);
    }
}
