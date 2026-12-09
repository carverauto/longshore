// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Spike: a Lean model and its proofs as the source, and the Rust machine
//! held to them.
//!
//! - `chart`: the `statechart!` declaration, generated from the Lean chart
//!   (`../lean/Spike/Chart.lean`) by `lake exe emit`.
//! - `primary`: the machine's data and the code of its guards and actions.
//! - `trace`: the abstraction from the Rust state to the model's, and one
//!   explored step as a line the Lean replay judges.
//!
//! The test `refine` holds `chart` to the Lean chart, explores every step
//! with stateright, and has the compiled Lean model replay them.

pub mod chart;
pub mod primary;
pub mod trace;
