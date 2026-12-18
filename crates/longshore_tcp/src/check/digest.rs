// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The check world in a model checker's digest: the backend, both sets,
//! and what a turn holds for its callers.

use super::World;
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::Io;

impl<IO: Io + Digest> World<IO> {
    /// Add everything that can change what comes next.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn digest(&self, d: &mut Digester) {
        let World {
            io,
            client,
            server,
            out,
            sends,
            ticking,
            // Which completions are whose: fixed when the world is built.
            classes: _,
            storage,
            // The certificate's name: fixed when the world is built.
            tls: _,
        } = self;
        io.digest(d);
        client.digest(d);
        server.digest(d);
        out.digest(d);
        d.add(sends);
        d.add(ticking);
        d.add(storage);
    }
}
