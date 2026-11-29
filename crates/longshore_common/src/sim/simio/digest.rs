// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the virtual world goes into the simulator's digest
//! ([`crate::sim::digest`]). Each struct names every field, so that a new
//! one cannot be left out without a decision.

use super::{SimSock, Virtual, SOCK_BUF};
use core::hash::{Hash, Hasher};

impl Hash for Virtual {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let Virtual {
            faults,
            rng,
            now,
            socks,
            files,
            disk,
            disk_faults,
            placed_faults,
            file_op_seq,
            // Counts for tests; the simulator never reads them.
            disk_counters: _,
            routes,
            path_limit,
            ring_base,
            ring_free,
            ring_free_len,
            ring_in_free,
            area,
            packets,
            ring_full,
            // A count for tests; the simulator never reads it.
            ring_full_count: _,
            accept_start,
            accept_len,
            keep_timing,
            no_delay,
            keep_alive,
        } = self;
        faults.hash(h);
        rng.hash(h);
        now.hash(h);
        socks.hash(h);
        files.hash(h);
        disk.hash(h);
        disk_faults.hash(h);
        placed_faults.hash(h);
        file_op_seq.hash(h);
        routes.hash(h);
        path_limit.hash(h);
        ring_base.hash(h);
        // Only the free stack's live part: what lies above it is never read.
        ring_free[..*ring_free_len].hash(h);
        ring_in_free.hash(h);
        area.hash(h);
        packets.digest(|s| socks[s].rx_len, h);
        ring_full.hash(h);
        accept_start.hash(h);
        accept_len.hash(h);
        keep_timing.hash(h);
        no_delay.hash(h);
        keep_alive.hash(h);
    }
}

impl Hash for SimSock {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let SimSock {
            state,
            addr,
            peer,
            rx,
            rx_head,
            rx_len,
            accepted_from,
            reuse_port,
            peer_closed,
            peer_wr_shut,
            wr_shut,
            rd_shut,
            reset,
            has_peer,
            segment,
        } = self;
        state.hash(h);
        addr.hash(h);
        peer.hash(h);
        // Only the bytes waiting to be received, in order: what is left of
        // bytes already taken is never read again.
        rx_head.hash(h);
        rx_len.hash(h);
        let first = (*rx_len).min(SOCK_BUF - rx_head);
        h.write(&rx[*rx_head..*rx_head + first]);
        h.write(&rx[..rx_len - first]);
        accepted_from.hash(h);
        reuse_port.hash(h);
        peer_closed.hash(h);
        peer_wr_shut.hash(h);
        wr_shut.hash(h);
        rd_shut.hash(h);
        reset.hash(h);
        has_peer.hash(h);
        segment.hash(h);
    }
}
