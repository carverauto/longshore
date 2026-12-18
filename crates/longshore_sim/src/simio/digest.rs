// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the virtual world goes into the simulator's digest
//! ([`longshore_common::digest`]). Each struct names every field, so that a new
//! one cannot be left out without a decision.

use super::{SimSock, Virtual, SOCK_BUF};
use core::hash::Hasher;
use longshore_common::digest::{Digest, Digester};

impl Digest for Virtual {
    fn digest(&self, d: &mut Digester) {
        let Virtual {
            faults,
            rng,
            now,
            socks,
            files,
            disk,
            disk_faults,
            file_op_seq,
            routes,
            cuts,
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
        d.add(&faults);
        d.write_u128(shared(rng));
        d.add(&now);
        socks.digest(d);
        d.add(&files);
        match disk {
            Some(disk) => {
                d.write_u8(1);
                d.write_u128(shared(disk));
            }
            None => d.write_u8(0),
        }
        d.add(&disk_faults);
        d.add(&file_op_seq);
        d.add(&routes);
        // Only when there is one: a world never cut digests as before.
        if !cuts.is_empty() {
            d.add(&cuts);
        }
        d.add(&path_limit);
        d.add(&ring_base);
        // Only the free stack's live part: what lies above it is never read.
        d.add(&ring_free[..*ring_free_len]);
        d.add(&ring_in_free);
        area.digest(d);
        packets.digest(|s| socks[s].rx_len, d);
        d.add(&ring_full);
        d.add(&accept_start);
        d.add(&accept_len);
        d.add(&keep_timing);
        d.add(&no_delay);
        d.add(&keep_alive);
    }
}

/// The 128 bits of a part that `ultrastate_sim` digests: the chooser, and
/// the disk with its fault rates and placed faults.
fn shared<T: ultrastate_sim::Digest>(part: &T) -> u128 {
    let mut d = ultrastate_sim::Digester::new();
    part.digest(&mut d);
    d.digest()
}

impl Digest for SimSock {
    fn digest(&self, d: &mut Digester) {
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
        d.add(&state);
        d.add(&addr);
        d.add(&peer);
        // Only the bytes waiting to be received, in order: what is left of
        // bytes already taken is never read again.
        d.add(&rx_head);
        d.add(&rx_len);
        let first = (*rx_len).min(SOCK_BUF - rx_head);
        d.write(&rx[*rx_head..*rx_head + first]);
        d.write(&rx[..rx_len - first]);
        d.add(&accepted_from);
        d.add(&reuse_port);
        d.add(&peer_closed);
        d.add(&peer_wr_shut);
        d.add(&wr_shut);
        d.add(&rd_shut);
        d.add(&reset);
        d.add(&has_peer);
        d.add(&segment);
    }
}
