// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A chooser in a digest and in a message.

use super::Chooser;
use core::hash::Hasher;
use longshore_common::digest::{Digest, Digester};

/// What of a chooser goes into a digest: what decides its later answers.
/// A seeded chooser's place in its sequence does; a scripted one's place in
/// its list does not, as that is how the state was reached, but the faults
/// it may still let fire do.
impl Digest for Chooser {
    fn digest(&self, d: &mut Digester) {
        match self {
            Chooser::Seeded(rng) => {
                d.write_u8(0);
                d.add(&rng);
            }
            Chooser::Scripted(s) => {
                d.write_u8(1);
                d.write_u32(s.budget);
                d.write_u32(s.free);
                d.write_u8(s.usual);
                d.add(&s.orders);
            }
        }
    }
}

impl core::fmt::Debug for Chooser {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Chooser::Seeded(_) => f.write_str("Seeded"),
            Chooser::Scripted(s) => f.debug_tuple("Scripted").field(s).finish(),
        }
    }
}
