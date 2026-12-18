// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Deterministic simulation of longshore's I/O layer, for tests.
//!
//! [`SimIo`] implements `longshore_common::io::Io` with virtual sockets and a virtual clock.
//! Every scheduling and fault decision comes from one seed: no threads, no
//! wall-clock time, no OS randomness, no hash maps. A client and its test
//! server run on the same `SimIo`.
//!
//! The crate is not published: tests name it as a development dependency.

pub mod choose;
pub mod packet;
pub mod scenario;
mod simio;

pub use packet::{End, PacketCounts, PacketError, PacketFaults, PacketLink, PacketSizes};
pub use simio::{Faults, SimIo, Virtual};
pub use ultrastate_sim::{DiskConfig, DiskFaultCounters, DiskFaults, PlacedFault};
