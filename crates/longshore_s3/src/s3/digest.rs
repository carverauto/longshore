// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The store in a model checker's digest: everything that can change what
//! it does next. Only with the `sim` feature.

use super::state::State;
use super::S3;
use longshore_common::sim::digest::{Digest, Digester};

/// Every field is named, so that a new one cannot be left out without a
/// decision.
impl Digest for S3 {
    fn digest(&self, d: &mut Digester) {
        let S3 {
            // Fixed when the store is built.
            root: _,
            cfg: _,
            client,
            slots,
            options,
            captures,
            creds,
            active,
            provider,
            // Fixed when the store is built.
            secure: _,
            // Counts for reports.
            credential_rotations: _,
            credential_failures: _,
            store_comparisons: _,
            small_segment_retired: _,
            resolver_cycles,
            said,
            aimed,
        } = self;
        client.digest(d);
        slots.digest(d);
        // What a busy slot sends and was last answered, by what it holds.
        for (i, slot) in slots.iter().enumerate() {
            if slot.state != State::Free {
                d.add(&options[i]);
                captures.digest_slot(i, d);
            }
        }
        captures.digest_polled(d);
        d.add(&creds);
        d.add(&active);
        d.add(&provider);
        d.add(&resolver_cycles);
        d.add(&(said, aimed));
    }
}
