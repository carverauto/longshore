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

/// Fault constants for Longshore's simulator. The 11 shared network and packet
/// faults forward to the inherent constants on [`Fault`] from `ultrastate_sim`
/// so trait-qualified and generic `T: LongshoreFaults` callers keep compiling.
pub trait LongshoreFaults {
    /// A connect is refused.
    const CONNECT_REFUSED: Fault;
    /// A stream socket is reset.
    const RESET: Fault;
    /// A send takes fewer bytes than offered.
    const SHORT_SEND: Fault;
    /// A receive returns fewer bytes than available.
    const PARTIAL_RECV: Fault;
    /// An operation is held back before completing.
    const DELAY: Fault;
    /// A datagram is dropped.
    const UDP_DROP: Fault;
    /// A completion is reported out of order.
    const REORDER: Fault;
    /// A packet is lost on a [`PacketLink`](crate::PacketLink).
    const LOSS: Fault;
    /// A packet is duplicated on a [`PacketLink`](crate::PacketLink).
    const DUPLICATE: Fault;
    /// A disk write settles as dropped or torn on power loss.
    const POWER_LOSS: Fault;
    /// A placed fault fires.
    const PLACED: Fault;
    /// A zero-copy receive goes through the copy path.
    const COPIED: Fault;
    /// The receive area's ring has no room to report in.
    const RING_FULL: Fault;
}

impl LongshoreFaults for Fault {
    const CONNECT_REFUSED: Fault = Fault::CONNECT_REFUSED;
    const RESET: Fault = Fault::RESET;
    const SHORT_SEND: Fault = Fault::SHORT_SEND;
    const PARTIAL_RECV: Fault = Fault::PARTIAL_RECV;
    const DELAY: Fault = Fault::DELAY;
    const UDP_DROP: Fault = Fault::UDP_DROP;
    const REORDER: Fault = Fault::REORDER;
    const LOSS: Fault = Fault::LOSS;
    const DUPLICATE: Fault = Fault::DUPLICATE;
    const POWER_LOSS: Fault = Fault::POWER_LOSS;
    const PLACED: Fault = Fault::PLACED;
    const COPIED: Fault = Fault::new("Copied");
    const RING_FULL: Fault = Fault::new("RingFull");
}
