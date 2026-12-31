// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Re-exported simulated packet link from `ultrastate_sim`.
//!
//! Note: [`PacketCounts`] getters in `ultrastate_sim` take `self` by value
//! rather than `&self`. Callers using `counts.iter().map(PacketCounts::sent)`
//! should migrate to `counts.iter().map(|c| c.sent())`.

pub use ultrastate_sim::{End, PacketCounts, PacketError, PacketFaults, PacketLink, PacketSizes};
