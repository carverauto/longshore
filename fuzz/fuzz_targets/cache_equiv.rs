// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! The equivalence check, driven by the fuzzer: a cache with every mode
//! on the simulator, in front of the in-tree origin, its reads held
//! against the origin's history while the input says what happens: reads
//! (whole, ranges, HEAD) by two clients, writes through the cache and
//! around it, notices, eviction to disk, restarts with the disk kept,
//! time passing, and the origin's misbehaviour and the network's faults.
//! Every answer is the whole content of the range asked of one version
//! the key's mode allows, a prefix of it in a response ended as failed,
//! or an error; the cache's books agree after every step; and at the end
//! nothing is left open and every chunk is free.
//!
//! The harness is the cache's own (`tests/common/equiv`), as the seeded
//! test `equivalence` runs it. The input's first byte sets the run up:
//! bit 0 the network's faults, bit 1 the origin's misbehaviour, bit 2
//! restarts, the rest the simulator's seed. The rest is the script, two
//! bytes an operation (`script::next`), at most `OPS` of them.

use libfuzzer_sys::fuzz_target;
use longshore_common::sim::Faults;

#[path = "../../crates/longshore_s3_cache/tests/common/peer.rs"]
#[allow(dead_code)]
mod peer;

#[path = "../../crates/longshore_s3_cache/tests/common/equiv/mod.rs"]
#[allow(dead_code, unused_imports)]
mod equiv;

/// Operations an input makes at most: a run's time is the simulator's.
const OPS: usize = 48;

fuzz_target!(|data: &[u8]| {
    let Some((&flags, script)) = data.split_first() else {
        return;
    };
    let setup = equiv::Setup {
        seed: u64::from(flags >> 3),
        faults: if flags & 1 == 0 {
            Faults::NONE
        } else {
            equiv::FAULTS
        },
        misbehave: flags & 2 != 0,
        restarts: flags & 4 != 0,
        keys: &equiv::ALL,
    };
    let script = &script[..script.len().min(2 * OPS)];
    if let Err(wrong) = equiv::run(&setup, &mut equiv::Bytes(script)) {
        panic!("{wrong}");
    }
});
