// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Properties (contract S1, S4, S5): the machines `statechart!` makes do
//! what an interpreter of their rows does, event by event and counter by
//! counter; and of graphs made at random, the interpreter keeps S1's
//! invariants and the drawing keeps its own; and of graphs of any rows,
//! the checker refuses each by a rule or accepts it whole (contract S3).

#[path = "../charts/every.rs"]
mod chart;
#[path = "../charts/deep.rs"]
mod deep_chart;
#[cfg(test)]
mod drawn;
#[cfg(test)]
mod interp;
#[path = "../charts/lamp.rs"]
mod lamp_chart;
#[path = "../charts/log.rs"]
mod log_chart;
#[cfg(test)]
mod machines;
#[path = "../charts/pelican.rs"]
mod pelican_chart;
#[path = "../charts/qhsmtst.rs"]
mod qhsmtst_chart;
#[cfg(test)]
mod random;
#[cfg(test)]
mod refusals;
#[path = "../charts/toaster.rs"]
mod toaster_chart;
#[cfg(test)]
mod walks;
#[cfg(test)]
mod worlds;
