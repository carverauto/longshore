// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Machines declared with `statechart!`, and what they do (contract S1).

#[path = "../charts/every.rs"]
mod chart;
#[cfg(test)]
mod counts;
#[cfg(test)]
mod deep;
#[path = "../charts/deep.rs"]
mod deep_chart;
#[cfg(test)]
mod draw;
#[cfg(test)]
mod edges;
#[cfg(test)]
mod every;
#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod lamp;
#[path = "../charts/lamp.rs"]
mod lamp_chart;
#[path = "../charts/log.rs"]
mod log_chart;
#[cfg(test)]
mod messages;
#[cfg(test)]
mod nets;
#[path = "../charts/nets.rs"]
mod nets_chart;
#[cfg(test)]
mod paper;
#[path = "../charts/pelican.rs"]
mod pelican_chart;
#[path = "../charts/qhsmtst.rs"]
mod qhsmtst_chart;
#[cfg(test)]
mod refused;
#[cfg(test)]
mod rows;
#[path = "../charts/toaster.rs"]
mod toaster_chart;
