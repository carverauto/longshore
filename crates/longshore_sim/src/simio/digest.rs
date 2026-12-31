// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the virtual world goes into the simulator's digest
//! ([`longshore_common::digest`]). Each struct names every field, so that a new
//! one cannot be left out without a decision.

use super::Virtual;
use core::hash::Hasher;
use longshore_common::digest::{Digest, Digester};

impl Digest for Virtual {
    fn digest(&self, d: &mut Digester) {
        let Virtual {
            faults,
            rng,
            now,
            sockets,
            files,
            disk,
            disk_faults,
            file_op_seq,
            ring_base,
            ring_free,
            ring_free_len,
            ring_in_free,
            area,
            ring_full,
            // A count for tests; the simulator never reads it.
            ring_full_count: _,
            accept_start,
            accept_len,
            armed_accepted,
            keep_timing,
            no_delay,
            keep_alive,
        } = self;
        d.add(&faults);
        d.write_u128(shared(rng));
        d.add(&now);
        d.write_u128(shared(sockets));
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
        d.add(&ring_base);
        // Only the free stack's live part: what lies above it is never read.
        d.add(&ring_free[..*ring_free_len]);
        d.add(&ring_in_free);
        area.digest(d);
        d.add(&ring_full);
        d.add(&accept_start);
        d.add(&accept_len);
        d.add(&armed_accepted);
        d.add(&keep_timing);
        d.add(&no_delay);
        d.add(&keep_alive);
    }
}

/// The 128 bits of a part that `ultrastate_sim` digests: the chooser, the
/// sockets, and the disk with its fault rates and placed faults.
fn shared<T: ultrastate_sim::Digest>(part: &T) -> u128 {
    let mut d = ultrastate_sim::Digester::new();
    part.digest(&mut d);
    d.digest()
}
