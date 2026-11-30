// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The set in a model checker's digest: everything that can change what it
//! does next. Its rings and stacks go in by their live items, not the room
//! behind them. Only with the `sim` feature.

use super::Net;
use crate::Transport;
use core::hash::{Hash, Hasher};
use longshore_common::sim::digest::{Digest, Digester};

/// Every field is named, so that a new one cannot be left out without a
/// decision.
impl<T: Transport + Digest> Digest for Net<T> {
    fn digest(&self, d: &mut Digester) {
        let Net {
            t,
            // Fixed when the set is built.
            cfg: _,
            gens,
            lgens,
            conns,
            spans,
            listeners,
            extents,
            zc,
            segs,
            segs_len,
            pins,
            pins_out,
            seg_pins,
            seg_parked,
            seg_waiters,
            seg_wait_head,
            seg_wait_len,
            chunks,
            returns,
            returns_len,
            ring_pending,
            ring_pending_len,
            free,
            free_len,
            deadlines,
            evq,
            ev_head,
            ev_len,
            work,
            work_len,
            // What `poll` works through, filled from `work` in each poll.
            working: _,
            turn,
            now,
            draining,
            drained_owed,
            drain_reported,
            tx_busy,
            names,
            // Counts for reports.
            coverage: _,
            ring_full_seen,
        } = self;
        t.digest(d);
        d.add(&(gens, lgens, conns, spans, listeners, extents, zc));
        d.add(&segs[..*segs_len]);
        d.add(&pins);
        d.add(&pins_out);
        d.add(&seg_pins);
        d.add(&seg_parked);
        ring(seg_waiters, *seg_wait_head, *seg_wait_len, d);
        d.add(&chunks);
        d.add(&returns[..*returns_len]);
        d.add(&ring_pending[..*ring_pending_len]);
        d.add(&free[..*free_len]);
        d.add(&deadlines);
        ring(evq, *ev_head, *ev_len, d);
        d.add(&work[..*work_len]);
        d.add(&(turn, now, draining, drained_owed, drain_reported));
        d.add(&(tx_busy, names, ring_full_seen));
    }
}

/// A ring's `len` items from `head`, in order.
fn ring<H: Hasher>(items: &[u32], head: usize, len: usize, h: &mut H) {
    len.hash(h);
    for k in 0..len {
        items[(head + k) % items.len()].hash(h);
    }
}
