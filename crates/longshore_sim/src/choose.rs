// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Where the simulator's random decisions come from: the chooser of
//! `ultrastate_sim`, which the simulated disk draws from too.
//!
//! Every draw the simulator makes goes through a [`Chooser`]: whether a
//! fault fires ([`Chooser::chance`]) and which of several outcomes happens
//! ([`Chooser::below`]). A [`Chooser::seeded`] chooser draws from [`Prng`],
//! so a seed gives the same run every time. A [`Chooser::scripted`] one
//! takes its answers from a [`Script`], which lets an explorer try every
//! answer to every decision in turn.
//!
//! A fault is a name. The disk's are constants of [`Fault`]; those of the
//! sockets, the packet link and the drivers are the constants of
//! [`LongshoreFaults`].

pub use ultrastate_sim::{Asked, Branch, Chooser, Decision, Fault, Kind, Prng, Script};

/// The faults that the simulator's sockets and packet link inject, and that
/// a driver draws, besides the disk's own constants of [`Fault`]. Each is
/// named as Longshore's simulator always named it.
pub trait LongshoreFaults {
    /// A connect is refused.
    const CONNECT_REFUSED: Fault;
    /// A connection is reset.
    const RESET: Fault;
    /// A send moves fewer bytes than asked.
    const SHORT_SEND: Fault;
    /// A receive returns fewer bytes than are waiting.
    const PARTIAL_RECV: Fault;
    /// A completion, or a packet on a link, is held back.
    const DELAY: Fault;
    /// A datagram is dropped.
    const UDP_DROP: Fault;
    /// A completion, or a packet on a link, arrives after later ones.
    const REORDER: Fault;
    /// A zero-copy receive goes through the copy path.
    const COPIED: Fault;
    /// The receive area's ring has no room to report in.
    const RING_FULL: Fault;
    /// A packet on a link is lost.
    const LOSS: Fault;
    /// A packet on a link arrives twice.
    const DUPLICATE: Fault;
    /// The machine loses power: what was not synced may be gone. Drawn by
    /// a driver, not by the simulator.
    const POWER_LOSS: Fault;
    /// A fault is placed on the next operation submitted
    /// (`SimIo::place_disk_fault`). Drawn by a driver, not by the
    /// simulator.
    const PLACED: Fault;
}

impl LongshoreFaults for Fault {
    const CONNECT_REFUSED: Fault = Fault::new("ConnectRefused");
    const RESET: Fault = Fault::new("Reset");
    const SHORT_SEND: Fault = Fault::new("ShortSend");
    const PARTIAL_RECV: Fault = Fault::new("PartialRecv");
    const DELAY: Fault = Fault::new("Delay");
    const UDP_DROP: Fault = Fault::new("UdpDrop");
    const REORDER: Fault = Fault::new("Reorder");
    const COPIED: Fault = Fault::new("Copied");
    const RING_FULL: Fault = Fault::new("RingFull");
    const LOSS: Fault = Fault::new("Loss");
    const DUPLICATE: Fault = Fault::new("Duplicate");
    const POWER_LOSS: Fault = Fault::new("PowerLoss");
    const PLACED: Fault = Fault::new("Placed");
}
