// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The set's records and queues in a model checker's digest: a queue by
//! its live items in order, not the room behind them; a free operation
//! record by its being free and its generation, since what its last
//! operation left is written again before it is read.

use super::{OState, OpRec, Ring, Stack};
use longshore_common::sim::digest::{Digest, Digester};

impl Digest for Ring {
    fn digest(&self, d: &mut Digester) {
        let Ring { items, head, len } = self;
        d.add(&len);
        for k in 0..*len {
            d.add(&items[(head + k) % items.len()]);
        }
    }
}

impl Digest for Stack {
    fn digest(&self, d: &mut Digester) {
        let Stack { items, len } = self;
        d.add(&items[..*len]);
    }
}

impl Digest for OpRec {
    fn digest(&self, d: &mut Digester) {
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
        d.add(&state);
        d.add(&generation);
        if *state == OState::Free {
            return;
        }
        d.add(&file);
        d.add(&file_gen);
        d.add(&work);
        d.add(&done);
        d.add(&reach);
        d.add(&stalls);
        d.add(&result);
        d.add(&raw);
        d.add(&lead);
        d.add(&next);
        d.add(&out);
        d.add(&sent);
    }
}
