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

/// Every field is named, so that a new one cannot be left out without a
/// decision.
impl<T: Transport + Hash> Hash for Net<T> {
    fn hash<H: Hasher>(&self, h: &mut H) {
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
        (t, gens, lgens, conns, spans, listeners, extents, zc).hash(h);
        segs[..*segs_len].hash(h);
        pins.hash(h);
        pins_out.hash(h);
        seg_pins.hash(h);
        seg_parked.hash(h);
        ring(seg_waiters, *seg_wait_head, *seg_wait_len, h);
        chunks.hash(h);
        returns[..*returns_len].hash(h);
        ring_pending[..*ring_pending_len].hash(h);
        free[..*free_len].hash(h);
        deadlines.hash(h);
        ring(evq, *ev_head, *ev_len, h);
        work[..*work_len].hash(h);
        (turn, now, draining, drained_owed, drain_reported).hash(h);
        (tx_busy, names, ring_full_seen).hash(h);
    }
}

/// A ring's `len` items from `head`, in order.
fn ring<H: Hasher>(items: &[u32], head: usize, len: usize, h: &mut H) {
    len.hash(h);
    for k in 0..len {
        items[(head + k) % items.len()].hash(h);
    }
}
