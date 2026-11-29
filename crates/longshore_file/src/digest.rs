// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The set in a model checker's digest: everything that can change what it
//! does next. Only with the `sim` feature.

use crate::state::{OState, Work};
use crate::Files;
use core::hash::{Hash, Hasher};

/// Every field is named, so that a new one cannot be left out without a
/// decision.
impl Hash for Files {
    fn hash<H: Hasher>(&self, h: &mut H) {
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
        files.hash(h);
        let per = config.sizes.spans_max as usize;
        for (i, r) in recs.iter().enumerate() {
            r.hash(h);
            if let (false, Work::Spans { count, .. }) = (r.state == OState::Free, r.work) {
                spans[i * per..i * per + count as usize].hash(h);
            }
        }
        waiting.hash(h);
        events.hash(h);
        shared_free.hash(h);
        path_free.hash(h);
        open_free.hash(h);
        broken_holds.hash(h);
    }
}
