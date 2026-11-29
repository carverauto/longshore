// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A chooser in a digest and in a message.

use super::Chooser;

/// What of a chooser goes into a digest: what decides its later answers.
/// A seeded chooser's place in its sequence does; a scripted one's place in
/// its list does not, as that is how the state was reached, but the faults
/// it may still let fire do.
impl core::hash::Hash for Chooser {
    fn hash<H: core::hash::Hasher>(&self, h: &mut H) {
        match self {
            Chooser::Seeded(rng) => {
                h.write_u8(0);
                rng.hash(h);
            }
            Chooser::Scripted(s) => {
                h.write_u8(1);
                h.write_u32(s.budget);
                h.write_u32(s.free);
                h.write_u8(s.usual);
                s.orders.hash(h);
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
