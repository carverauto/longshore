// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The kernel transport in a model checker's digest. Only with the `sim`
//! feature.

use super::KernelTransport;
use core::hash::{Hash, Hasher};
use longshore_common::io::Io;

impl<IO: Io> Hash for KernelTransport<IO> {
    fn hash<H: Hasher>(&self, h: &mut H) {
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
        armed.hash(h);
        pieces.hash(h);
        accepting.hash(h);
        flight.hash(h);
        taken.hash(h);
        secure.hash(h);
    }
}
