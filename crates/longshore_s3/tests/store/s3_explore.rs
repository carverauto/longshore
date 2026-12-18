// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The S3 store explored: every decision of a short run answered in every
//! way the bounds allow, against the in-tree server on one simulated `Io`.

#[cfg(test)]
#[path = "creds_world.rs"]
#[expect(
    dead_code,
    reason = "the credential world is shared with the credential tests; this binary uses part of it"
)]
mod creds_world;
#[cfg(test)]
use ultrastate_sweep as explore;

/// The explorer keeps a world in an arena this allocator gives it;
/// everything else goes to the system's.
#[cfg(all(test, unix))]
#[global_allocator]
static ALLOC: explore::Arena<std::alloc::System> = explore::Arena::new(std::alloc::System);
#[cfg(test)]
#[path = "s3_explore/multipart.rs"]
mod multipart;
#[cfg(test)]
#[path = "s3_explore/object_lock.rs"]
mod object_lock;
#[cfg(test)]
#[path = "s3_explore/scenario.rs"]
mod scenario;
#[cfg(test)]
#[path = "s3_explore/setup.rs"]
mod setup;

/// Explore `scenario` in the arena, print what it covered, and fail with
/// what it found, if anything.
#[cfg(test)]
fn covered<S: explore::KeptInArena>(scenario: &S) -> explore::ExploreReport {
    let report = explore::explore(scenario).unwrap_or_else(|e| panic!("{e}"));
    let test = std::thread::current();
    println!("explore: {}: {report}", test.name().unwrap_or("?"));
    report
}
