// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! [`SimIo`]: the engine over the virtual world, as a type of this crate.

use super::{Faults, Virtual};
use crate::choose::Chooser;
use core::ops::{Deref, DerefMut};
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::engine::Engine;
use longshore_common::io::Limits;

mod handed_on;

/// Deterministic simulator: an [`Engine`] over the [`Virtual`] world.
///
/// It dereferences to the engine, so the engine's own methods
/// ([`Engine::world`], [`Engine::trace_hash`], [`Engine::peek`] and the
/// rest) are called on it directly. It implements `Io` and [`Digest`] by
/// handing every call on to the engine.
pub struct SimIo {
    engine: Engine<Virtual>,
}

impl SimIo {
    /// A simulator with the slots `limits` asks for and no disk. `seed` decides
    /// every random choice, so a run with the same seed repeats exactly;
    /// `faults` says how often the network misbehaves.
    pub fn new(limits: Limits, seed: u64, faults: Faults) -> SimIo {
        SimIo {
            engine: Engine::with_world(limits, Virtual::new(limits, seed, faults)),
        }
    }

    /// A simulator like [`new`](Self::new) whose random choices are made by
    /// `chooser`, seeded or scripted. `seed` still sets the receive area's
    /// one fixed size.
    pub fn with_chooser(limits: Limits, seed: u64, faults: Faults, chooser: Chooser) -> SimIo {
        SimIo {
            engine: Engine::with_world(
                limits,
                Virtual::with_chooser(limits, seed, faults, chooser),
            ),
        }
    }

    /// A simulator like [`new`](Self::new) with custom route and cut table
    /// capacities allocated once at setup (default: 64 each).
    pub fn with_table_sizes(
        limits: Limits,
        seed: u64,
        faults: Faults,
        max_routes: u32,
        max_cuts: u32,
    ) -> SimIo {
        SimIo {
            engine: Engine::with_world(
                limits,
                Virtual::with_chooser_and_tables(
                    limits,
                    seed,
                    faults,
                    Chooser::seeded(seed),
                    max_routes,
                    max_cuts,
                ),
            ),
        }
    }
}

impl Deref for SimIo {
    type Target = Engine<Virtual>;

    #[inline]
    fn deref(&self) -> &Engine<Virtual> {
        &self.engine
    }
}

impl DerefMut for SimIo {
    #[inline]
    fn deref_mut(&mut self) -> &mut Engine<Virtual> {
        &mut self.engine
    }
}

impl Digest for SimIo {
    #[inline]
    fn digest(&self, d: &mut Digester) {
        self.engine.digest(d);
    }
}
