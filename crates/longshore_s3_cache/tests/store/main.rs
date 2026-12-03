// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The storage half of the cache: its plan, what it knows of objects,
//! where blocks are, and which stay. A store does no I/O, so these tests
//! need no backend: only the hold counts of the chunks it is given. Its
//! books are checked after every call (`Store::audit`).

#[cfg(test)]
mod clock;
#[cfg(test)]
mod counting;
#[cfg(test)]
mod cycles;
#[cfg(test)]
mod deck;
#[cfg(test)]
mod demoting;
#[cfg(test)]
mod describing;
#[cfg(test)]
mod drives;
#[cfg(test)]
mod evicting;
#[cfg(test)]
mod knowing;
#[cfg(test)]
mod lives;
#[cfg(test)]
mod loaded;
#[cfg(test)]
mod logging;
#[cfg(test)]
mod marked;
#[cfg(test)]
mod opening;
#[cfg(test)]
mod plan;
#[cfg(test)]
mod points;
#[cfg(test)]
mod policy;
#[cfg(test)]
mod props;
#[cfg(test)]
mod reading;
#[cfg(test)]
mod reserve;
#[cfg(test)]
mod restarts;
#[cfg(test)]
mod restoring;
#[cfg(test)]
mod rewriting;
#[cfg(test)]
mod saving;
#[cfg(test)]
mod scripted;
#[cfg(test)]
mod shelf;
#[cfg(test)]
mod span;
#[cfg(test)]
mod starting;
#[cfg(test)]
mod stopping;
#[cfg(test)]
mod taking;
#[cfg(test)]
mod tier;
