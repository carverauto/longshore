// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A TLS stream pair explored: every decision of a short run answered in
//! every way the bounds allow, on one simulated `Io`, with handshakes
//! seeded so that each replay of a run is the same run.

#[cfg(test)]
use ultrastate_sweep as explore;
#[cfg(test)]
#[path = "tls_explore/key_update.rs"]
mod key_update;
#[cfg(test)]
#[path = "tls_explore/scenario.rs"]
mod scenario;
#[cfg(test)]
#[path = "tls_explore/world.rs"]
mod world;

/// Explore `scenario` by replay, print what it covered, and fail with what
/// it found, if anything. Every handshake holds memory AWS-LC allocates
/// for itself, which neither the arena nor a clone can copy: a world is
/// put back by running its answers again on a fresh one.
#[cfg(test)]
fn covered<S: explore::Scenario>(scenario: &S) -> explore::ExploreReport {
    let report = explore::explore_replayed(scenario).unwrap_or_else(|e| panic!("{e}"));
    let test = std::thread::current();
    println!("explore: {}: {report}", test.name().unwrap_or("?"));
    report
}
