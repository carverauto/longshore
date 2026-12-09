// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Generated from `lean/Spike/Chart.lean` by `lake exe emit`; do not edit.
//! The Lean chart is the source: the theorems of `lean/Spike/Proofs.lean`
//! are proved over it, and this is the structure the Rust machine runs.

use crate::primary::{Core, Ev};
use longshore_statechart::{signals, statechart};

signals! {
    /// The chart's signals, in the Lean chart's order.
    pub enum Sig { SUBMIT, PREPARE_OK, FLUSHED, PEER_MISSED, PEER_BACK }
}

statechart! {
    machine Primary, context Core, event Ev, signal Sig;
    initial -> guarded;

    state guarded {
        SUBMIT / prepare;
        PREPARE_OK, FLUSHED / tally {
            [commits_on_disks] / commit_on_disks;
            [else];
        }
        PEER_BACK {
            [all_reachable] -> fast;
            [else];
        }
    }

    state fast {
        SUBMIT / prepare;
        PREPARE_OK, FLUSHED / tally {
            [commits_in_memory] / commit_in_memory;
            [else];
        }
        PEER_MISSED -> guarded;
    }
}
