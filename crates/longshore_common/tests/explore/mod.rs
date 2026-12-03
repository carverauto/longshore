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
//! Included by tests with `#[path]`; stateright is a development
//! dependency only.

#[cfg(unix)]
pub mod arena;
mod audit;
mod model;
mod replay;
mod run;
mod scenario;
#[cfg(unix)]
mod snap;

pub use model::{FINISHED, NO_CYCLE, SETTLED};
pub use run::{check, explore, replay_broken, Failure, Limit};
pub use scenario::{Bounds, Scenario, Seen, Stepped};
