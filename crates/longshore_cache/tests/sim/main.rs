// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cache on the simulator: hand-driven clients against it on one
//! simulated backend, with and without injected faults, the cache's books
//! checked after every step. `tests/units` has each transition by itself.

#[cfg(test)]
mod exchanges;
#[cfg(test)]
mod faults;
#[cfg(test)]
#[path = "../common/peer.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests, the allocation test and the exploration; each uses part of it"
)]
mod peer;
#[cfg(test)]
#[path = "../common/rig.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests, the allocation test and the exploration; each uses part of it"
)]
mod rig;
#[cfg(test)]
mod shared;
#[cfg(test)]
mod stop;
