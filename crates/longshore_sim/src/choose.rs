// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Where the simulator's random decisions come from: the chooser of
//! `ultrastate_sim`, which the simulated disk, sockets, and packet link draw
//! from too.
//!
//! Every draw the simulator makes goes through a [`Chooser`]: whether a
//! fault fires ([`Chooser::chance`]) and which of several outcomes happens
//! ([`Chooser::below`]). A [`Chooser::seeded`] chooser draws from [`Prng`],
//! so a seed gives the same run every time. A [`Chooser::scripted`] one
//! takes its answers from a [`Script`], which lets an explorer try every
//! answer to every decision in turn.
//!
//! Shared disk, socket, and packet-link fault names are inherent constants
//! of [`Fault`] from `ultrastate_sim`. Longshore's receive-area faults stay
//! in [`LongshoreFaults`].

pub use ultrastate_sim::{Asked, Branch, Chooser, Decision, Fault, Kind, Prng, Script};

/// Fault constants specific to Longshore's receive area, besides the shared
/// constants on [`Fault`].
pub trait LongshoreFaults {
    /// A zero-copy receive goes through the copy path.
    const COPIED: Fault;
    /// The receive area's ring has no room to report in.
    const RING_FULL: Fault;
}

impl LongshoreFaults for Fault {
    const COPIED: Fault = Fault::new("Copied");
    const RING_FULL: Fault = Fault::new("RingFull");
}
