// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a cache counts for the program that drives it. Read to report,
//! never to decide: under `--cfg longshore_explore` every count is 0.

use longshore_common::diag::Count;

/// A cache's counts since it was built.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Counts {
    pub(crate) accepted: Count,
    pub(crate) accept_failed: Count,
    pub(crate) closed: Count,
    pub(crate) requests: Count,
    pub(crate) busy: Count,
    pub(crate) bad: Count,
    pub(crate) stray: Count,
}

impl Counts {
    /// Connections accepted.
    #[must_use]
    pub const fn accepted(&self) -> u64 {
        self.accepted.get()
    }

    /// Accepts that failed.
    #[must_use]
    pub const fn accept_failed(&self) -> u64 {
        self.accept_failed.get()
    }

    /// Connections closed, by either side.
    #[must_use]
    pub const fn closed(&self) -> u64 {
        self.closed.get()
    }

    /// Request heads read whole.
    #[must_use]
    pub const fn requests(&self) -> u64 {
        self.requests.get()
    }

    /// Answers of 503 `SlowDown` sent whole.
    #[must_use]
    pub const fn busy(&self) -> u64 {
        self.busy.get()
    }

    /// Answers of 400 sent whole, to what could not be read as a request.
    #[must_use]
    pub const fn bad(&self) -> u64 {
        self.bad.get()
    }

    /// Completions in the cache's range of tokens that nothing in flight
    /// answered to. Always 0 unless the backend, or the routing of
    /// completions, is at fault.
    #[must_use]
    pub const fn stray(&self) -> u64 {
        self.stray.get()
    }
}
