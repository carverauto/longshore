// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cache serving TLS on the simulator: each request run once in the
//! clear and once over TLS, and what the clients received compared byte
//! for byte; slow clients and faults over TLS; handshakes that fail. Only
//! with the `tls` feature.

#[cfg(test)]
mod client;
#[cfg(test)]
mod failing;
#[cfg(test)]
#[path = "../common/front.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests and the allocation test; each uses part of it"
)]
mod front;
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
mod serving;
#[cfg(test)]
mod shards;
#[cfg(test)]
mod stage;
