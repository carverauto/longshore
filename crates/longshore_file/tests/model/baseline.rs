// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The seeded runs, fingerprinted. A change to how the model draws (moving
//! it onto a `Chooser`, task 3.2 of `add-protocol-explorations`) must give
//! every seed the same run, and so the same fingerprint. A change to what
//! the model does may change them: then the new values are written here
//! with the reason.

use crate::campaigns::run;
use crate::world::Campaign;

/// Seeds fingerprinted in each campaign, in every build.
const SEEDS: u64 = 40;

/// FNV-1a over each seed's statistics, in seed order.
fn fingerprint(campaign: Campaign) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for seed in 0..SEEDS {
        for b in format!("{:?}", run(campaign, seed, false)).bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

#[test]
fn seeded_runs_keep_their_fingerprints() {
    let want = [
        (Campaign::Clean, 0xf32a_4c78_50f8_a9d9),
        (Campaign::Reported, 0x3ec3_f076_6fa5_946d),
        (Campaign::SyncFails, 0x2398_d8f6_0708_0ddc),
        (Campaign::Torn, 0xc17c_4cb7_c862_2fd0),
        (Campaign::PowerLoss, 0x8a42_ca0c_5c8a_fdfa),
        (Campaign::Silent, 0x22f1_5855_e621_a4bd),
    ];
    let got: Vec<(Campaign, u64)> = want.iter().map(|&(c, _)| (c, fingerprint(c))).collect();
    assert_eq!(got, want);
}
