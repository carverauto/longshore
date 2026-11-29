// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of a pool goes into a model checker's digest. Only with `sim`.

use super::Pool;
use crate::sync::unpoisoned;
use core::hash::{Hash, Hasher};

impl Pool {
    /// The free slots, in the order they are taken. The waiters are left
    /// out: they decide only whom a returned slot wakes, and a waiter's id
    /// comes from a process-wide counter, so it differs between runs that
    /// are otherwise the same.
    pub(crate) fn digest<H: Hasher>(&self, h: &mut H) {
        unpoisoned(self.state.lock()).free.hash(h);
    }
}
