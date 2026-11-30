// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The set in a model checker's digest: everything that can change what it
//! does next. Only with the `sim` feature.

use crate::state::{OState, Work};
use crate::Files;
use longshore_common::sim::digest::{Digest, Digester};

/// Every field is named, so that a new one cannot be left out without a
/// decision.
impl Digest for Files {
    fn digest(&self, d: &mut Digester) {
        let Files {
            // Fixed when the set is built.
            config,
            limits: _,
            files,
            recs,
            spans,
            // Room a sequence's chain is built in and submitted from at
            // once: filled before every use.
            chain: _,
            waiting,
            events,
            shared_free,
            path_free,
            open_free,
            // Fixed when the set is built.
            small_first: _,
            broken_holds,
        } = self;
        d.add(&files);
        let per = config.sizes.spans_max as usize;
        for (i, r) in recs.iter().enumerate() {
            r.digest(d);
            if let (false, Work::Spans { count, .. }) = (r.state == OState::Free, r.work) {
                d.add(&spans[i * per..i * per + count as usize]);
            }
        }
        waiting.digest(d);
        events.digest(d);
        shared_free.digest(d);
        path_free.digest(d);
        open_free.digest(d);
        d.add(&broken_holds);
    }
}
