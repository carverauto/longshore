// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the answer cells goes into a model checker's digest. Only with
//! `sim`.

use super::Cells;
use crate::sync::unpoisoned;
use core::hash::{Hash, Hasher};

impl<A: Hash> Cells<A> {
    /// Each cell: sent, its answer, its tag, detached. A waker is left out:
    /// it decides only whom an answer wakes.
    pub(crate) fn digest<H: Hasher>(&self, h: &mut H) {
        for cell in self.cells.iter() {
            let s = unpoisoned(cell.state.lock());
            (s.sent, &s.answer, s.tag, s.detached).hash(h);
        }
    }
}
