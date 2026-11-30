// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The kernel transport in a model checker's digest. Only with the `sim`
//! feature.

use super::KernelTransport;
use longshore_common::sim::digest::{Digest, Digester};

use longshore_common::io::Io;

impl<IO: Io> Digest for KernelTransport<IO> {
    fn digest(&self, d: &mut Digester) {
        let KernelTransport {
            // Fixed when the transport is built.
            token_base: _,
            conns: _,
            listeners: _,
            sock_base: _,
            armed,
            pieces,
            accepting,
            flight,
            // Fixed when the transport is built.
            lent_base: _,
            lends: _,
            taken,
            secure,
            io: _,
        } = self;
        d.add(&armed);
        d.add(&pieces);
        d.add(&accepting);
        d.add(&flight);
        d.add(&taken);
        secure.digest(d);
    }
}
