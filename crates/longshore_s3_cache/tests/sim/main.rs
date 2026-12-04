// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cache on the simulator: hand-driven clients against it on one
//! simulated backend, with and without injected faults, the cache's books
//! checked after every step. `tests/units` has each transition by itself.

#[cfg(test)]
mod asking;
#[cfg(test)]
mod bounds;
#[cfg(test)]
mod checked;
#[cfg(test)]
mod cluster;
#[cfg(test)]
mod cluster_world;
#[cfg(test)]
mod described;
#[cfg(test)]
#[path = "../common/equiv/mod.rs"]
mod equiv;
#[cfg(test)]
#[path = "equiv.rs"]
mod equivalence;
#[cfg(test)]
mod exchanges;
#[cfg(test)]
mod faults;
#[cfg(test)]
mod fresh;
#[cfg(test)]
#[path = "../common/front.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests and the allocation test; each uses part of it"
)]
mod front;
#[cfg(test)]
mod hops;
#[cfg(test)]
mod listing;
#[cfg(test)]
mod meeting;
#[cfg(test)]
mod modes;
#[cfg(test)]
mod named;
#[cfg(test)]
#[path = "../common/peer.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests, the allocation test and the exploration; each uses part of it"
)]
mod peer;
#[cfg(test)]
mod pieces;
#[cfg(test)]
mod reads;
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
mod short;
#[cfg(test)]
mod signed;
#[cfg(test)]
mod stop;
#[cfg(test)]
mod stream;
#[cfg(test)]
mod through;
#[cfg(test)]
mod uploads;
#[cfg(test)]
mod world;
#[cfg(test)]
mod writes;
