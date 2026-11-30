// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The model's state digested for the explorer.

use super::State;
use longshore_common::sim::digest::{Digest, Digester};

/// Every field, the inodes by the part of them a run has touched.
impl Digest for State {
    fn digest(&self, d: &mut Digester) {
        let State {
            inodes,
            names,
            sub,
            handles,
            stale,
            pending,
            seqs,
            ours,
            last_gen,
            clock,
            epoch,
        } = self;
        inodes.digest(d);
        d.add(&(names, sub, handles, stale, pending, seqs, ours));
        d.add(&(last_gen, clock, epoch));
    }
}
