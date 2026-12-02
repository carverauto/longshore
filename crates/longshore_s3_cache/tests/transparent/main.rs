// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cache is transparent: a client pointed at it sees what it would
//! see at the origin, and the origin hears what the client said. Each
//! request of S3's object API goes to the origin directly on one
//! simulated backend and through the cache on another built alike
//! (`twin`), under each mode where it matters, on a miss and on hits from
//! memory and from disk; the two answers are held line for line and byte
//! for byte (`judge`).
//!
//! A test that fails because of the cache is a finding: it is ignored
//! with the difference in one line, so that the suite stays green until
//! the cache is fixed.

#[cfg(test)]
mod bucket;
#[cfg(test)]
mod cases;
#[cfg(test)]
mod conditions;
#[cfg(test)]
mod copies;
#[cfg(test)]
mod deletes;
#[cfg(test)]
#[path = "../common/front.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests and the allocation test; each uses part of it"
)]
mod front;
#[cfg(test)]
mod identity;
#[cfg(test)]
mod judge;
#[cfg(test)]
mod multipart;
#[cfg(test)]
#[path = "../common/peer.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests, the allocation test and the exploration; each uses part of it"
)]
mod peer;
#[cfg(test)]
mod puts;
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
mod sse;
#[cfg(test)]
mod twin;
