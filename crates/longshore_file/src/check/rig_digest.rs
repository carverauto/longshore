// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The rig in a model checker's digest: the backend through its spy, the
//! set, the extents, and what the rig holds between a turn and its caller.

use super::Rig;
use longshore_common::sim::digest::{Digest, Digester};
use longshore_common::sim::SimIo;

impl Rig<SimIo> {
    /// Add what can change what comes next, the caller having judged every
    /// operation before number `since` (see `Spy::digest`).
    pub fn digest(&self, since: u64, d: &mut Digester) {
        let Rig {
            io,
            files,
            x,
            // Fixed when the rig is built.
            limits: _,
            config: _,
            out,
            events,
            // Numbers the events; a caller takes them in order.
            seq: _,
            foreign,
            // The extents taken last, for reports of holds.
            known: _,
            taken: _,
        } = self;
        io.digest(since, d);
        files.digest(d);
        d.add(x);
        out.digest(d);
        d.add(&events.len());
        for (_, e) in events {
            d.add(e);
        }
        d.add(foreign);
    }
}
