// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The faults a chooser tells apart.

/// A fault the simulator may inject, named so a scripted chooser can tell
/// them apart and a fault budget can count them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fault {
    /// A connect is refused.
    ConnectRefused,
    /// A connection is reset.
    Reset,
    /// A send moves fewer bytes than asked.
    ShortSend,
    /// A receive returns fewer bytes than are waiting.
    PartialRecv,
    /// A bit of a datagram or of bytes read from the disk is flipped.
    BitFlip,
    /// A completion, or a packet on a link, is held back.
    Delay,
    /// A datagram is dropped.
    UdpDrop,
    /// A completion, or a packet on a link, arrives after later ones.
    Reorder,
    /// A zero-copy receive goes through the copy path.
    Copied,
    /// The receive area's ring has no room to report in.
    RingFull,
    /// A packet on a link is lost.
    Loss,
    /// A packet on a link arrives twice.
    Duplicate,
    /// A sync fails.
    SyncFail,
    /// A write is lost and the loss reported.
    LostReported,
    /// A write is lost silently.
    LostSilent,
    /// A write stops at a sector boundary.
    ShortWrite,
    /// A write is torn and the tear reported.
    TornReported,
    /// A write is torn silently.
    TornSilent,
    /// A write lands at another offset.
    Misdirected,
    /// A read fails at a sector.
    ReadError,
    /// A space reservation is refused.
    ReserveRefused,
    /// A hole punch is refused.
    PunchRefused,
    /// The machine loses power: what was not synced may be gone. Drawn by
    /// a driver, not by the simulator.
    PowerLoss,
    /// A fault is placed on the next operation submitted
    /// (`SimIo::place_disk_fault`). Drawn by a driver, not by the
    /// simulator.
    Placed,
}

impl Fault {
    pub(super) const fn bit(self) -> u32 {
        1 << self as u32
    }
}
