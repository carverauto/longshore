// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cache's transitions, one at a time, on a backend that does nothing:
//! each test sees every operation the cache submits and decides how it
//! completes. The simulator's view of the same code is `tests/sim`.

#[cfg(test)]
mod answers;
#[cfg(test)]
mod bench;
#[cfg(test)]
mod closing;
#[cfg(test)]
mod digest;
#[cfg(test)]
#[path = "../common/fake.rs"]
mod fake;
#[cfg(test)]
mod hits;
#[cfg(test)]
mod listening;
#[cfg(test)]
mod plan;
#[cfg(test)]
mod relaying;
#[cfg(test)]
mod room;
#[cfg(test)]
mod routing;
#[cfg(test)]
mod serving;
#[cfg(test)]
mod stopping;
#[cfg(test)]
mod tls;
#[cfg(test)]
mod writes;
