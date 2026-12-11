// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Exhaustive exploration of the real code with stateright.
//!
//! A [`Scenario`] steps real code on the simulator, and the simulator asks
//! every decision of a scripted chooser. [`explore`] tries every answer to
//! every decision within the scenario's [`Bounds`], merging lists of
//! answers that reach the same state by its digest, checking each first
//! merge with an audit, and fails with the shortest list of answers that
//! breaks a property. [`replay_broken`] replays such a list as an ordinary
//! test.
//!
//! A crate of its own, never published, which tests name as a
//! development dependency: longshore's explorations by path, and other
//! repositories' as a git dependency. A test binary that explores installs
//! [`arena::Arena`] as its global allocator. [`history`] judges the
//! histories of the `loom` model checks.

// A test harness: a broken scenario, a property that breaks or a world
// that cannot be copied stops the test that runs it, by design.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "a harness for tests, which stop on what they cannot go on from"
)]

#[cfg(unix)]
pub mod arena;
mod audit;
pub mod history;
mod model;
mod replay;
mod run;
mod scenario;
#[cfg(unix)]
mod snap;

pub use model::{FINISHED, NO_CYCLE, SETTLED};
pub use run::{check, explore, replay_broken, Failure, Limit};
pub use scenario::{Bounds, Scenario, Seen, Stepped};
