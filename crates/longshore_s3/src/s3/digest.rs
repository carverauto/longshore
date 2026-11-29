// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The store in a model checker's digest: everything that can change what
//! it does next. Only with the `sim` feature.

use super::S3;
use core::hash::{Hash, Hasher};

/// Every field is named, so that a new one cannot be left out without a
/// decision.
impl Hash for S3 {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let S3 {
            // Fixed when the store is built.
            root: _,
            cfg: _,
            client,
            slots,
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
        } = self;
        client.hash(h);
        slots.hash(h);
        creds.hash(h);
        active.hash(h);
        provider.hash(h);
        resolver_cycles.hash(h);
    }
}
