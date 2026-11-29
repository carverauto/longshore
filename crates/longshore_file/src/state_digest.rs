// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The set's records and queues in a model checker's digest: a queue by
//! its live items in order, not the room behind them; a free operation
//! record by its being free and its generation, since what its last
//! operation left is written again before it is read.

use super::{OState, OpRec, Ring, Stack};
use core::hash::{Hash, Hasher};

impl Hash for Ring {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Ring { items, head, len } = self;
        len.hash(h);
        for k in 0..*len {
            items[(head + k) % items.len()].hash(h);
        }
    }
}

impl Hash for Stack {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Stack { items, len } = self;
        items[..*len].hash(h);
    }
}

impl Hash for OpRec {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let OpRec {
            state,
            generation,
            file,
            file_gen,
            work,
            done,
            reach,
            stalls,
            result,
            raw,
            lead,
            next,
            out,
            sent,
        } = self;
        state.hash(h);
        generation.hash(h);
        if *state == OState::Free {
            return;
        }
        file.hash(h);
        file_gen.hash(h);
        work.hash(h);
        done.hash(h);
        reach.hash(h);
        stalls.hash(h);
        result.hash(h);
        raw.hash(h);
        lead.hash(h);
        next.hash(h);
        out.hash(h);
        sent.hash(h);
    }
}
