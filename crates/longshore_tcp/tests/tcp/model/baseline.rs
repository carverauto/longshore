// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The seeded runs, fingerprinted by their traces. A change to how the
//! model takes its steps (from a `Chooser` under exploration, task 4.2 of
//! `add-protocol-explorations`) must give every seed the same run, and so
//! the same fingerprint. A change to what the model does may change them:
//! then the new values are written here with the reason. Flipped bits are
//! left out: their course depends on a handshake's random bytes.

use super::drive::run_in;
use super::steps::generate;
use super::world::Campaign;

/// Seeds fingerprinted in each campaign, and steps of each run.
const SEEDS: u64 = 8;
const STEPS: usize = 3000;

/// FNV-1a over each seed's trace, in seed order.
fn fingerprint(campaign: Campaign) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for seed in 0..SEEDS {
        let trace = match run_in(campaign, seed, &generate(seed, STEPS), false) {
            Ok(stats) => stats.trace,
            Err(f) => panic!("{campaign:?}, seed {seed}, step {}: {}", f.step, f.why),
        };
        for b in trace.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

#[test]
fn seeded_runs_keep_their_fingerprints() {
    let want = [
        (Campaign::Usual, 0x58ce_191e_d293_eef2),
        (Campaign::Resets, 0x3372_a3aa_99c8_acc6),
        (Campaign::Slow, 0x81de_f762_a134_6d70),
        (Campaign::Delays, 0x439c_d093_b95f_4ffc),
        (Campaign::Refusals, 0x9902_c5e7_d97f_d542),
        (Campaign::Area, 0x11a8_9423_e74b_09d9),
    ];
    let got: Vec<(Campaign, u64)> = want.iter().map(|&(c, _)| (c, fingerprint(c))).collect();
    assert_eq!(got, want);
}
