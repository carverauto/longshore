// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The spy in a model checker's digest. Its counts only grow, and a caller
//! reads them only against one another, so what goes in is how many
//! operations are out, the room left and the reads to cut, and the record
//! of the operations given since `since`, numbered from it: the ones the
//! caller has not yet judged.

use super::Spy;
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::Io;

impl<IO: Io + Digest> Spy<IO> {
    /// Add what can change what comes next, the caller having judged every
    /// operation before number `since`.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn digest(&self, since: u64, d: &mut Digester) {
        let Spy {
            inner,
            log: _,
            // What completed, for a caller that asks: none of this one's.
            results: _,
            submitted,
            completed,
            chains,
            // Counts for the caller's reports.
            refused: _,
            clock_reads: _,
            ticks: _,
            room,
            cut_reads,
        } = self;
        assert!(
            *cut_reads == 0,
            "a digest of a spy cutting reads would need every operation it holds"
        );
        inner.digest(d);
        d.add(&(submitted - completed));
        d.add(room);
        for n in since..*submitted {
            match self.at(n) {
                Some(s) => {
                    d.add(&(n - since));
                    d.add(&s.token);
                    d.add(&s.op);
                    d.add(&s.chain.map(|(c, i, len)| (chains - c, i, len)));
                }
                None => d.add(&u64::MAX),
            }
        }
    }
}
