// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A TLS stream pair explored: every decision of a short run answered in
//! every way the bounds allow, on one simulated `Io`, with handshakes
//! seeded so that each replay of a run is the same run.

#[cfg(test)]
#[path = "../../../longshore_common/tests/explore/mod.rs"]
#[expect(
    dead_code,
    unused_imports,
    reason = "the explorer is shared by every exploration; this one uses part of it"
)]
mod explore;
#[cfg(test)]
#[path = "tls_explore/key_update.rs"]
mod key_update;
#[cfg(test)]
#[path = "tls_explore/scenario.rs"]
mod scenario;
#[cfg(test)]
#[path = "tls_explore/world.rs"]
mod world;
