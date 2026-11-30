// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a cache reports to the program that drives it.

/// What [`crate::Cache::next_event`] reports.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[non_exhaustive]
pub enum Event {
    /// The cache was asked to stop, and has: its listener is closed, every
    /// answer that was being sent has been sent or its connection lost,
    /// and every connection is closed. Reported once.
    Stopped,
}
