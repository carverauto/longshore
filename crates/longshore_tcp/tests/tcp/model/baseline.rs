// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The seeded runs, fingerprinted by their traces. A change to how the
//! model takes its steps (from a `Chooser` under exploration, task 4.2 of
//! `add-protocol-explorations`) must give every seed the same run, and so
//! the same fingerprint. A change to what the model does may change them:
//! then the new values are written here with the reason.
//!
//! Only runs over plain TCP are fingerprinted. A run's trace hashes every
//! completion the simulated backend delivers, bytes moved and times
//! included, so a run over TLS would fold in the sizes of the handshake's
//! records, which rustls decides and changes between releases (0.23.46 to
//! 0.23.48 did): its fingerprint would pin a dependency's version, not this
//! crate's behaviour. A plain run executes longshore's code alone (the
//! simulator, `Net`, the model), so no dependency update moves it. The TLS
//! runs are held by the model's other tests, which check properties, not
//! stored values. Flipped bits are left out too: they run over TLS.

use super::drive::run_in;
use super::steps::generate;
use super::world::Campaign;

/// Seeds fingerprinted in each campaign, and steps of each run.
const SEEDS: usize = 8;
const STEPS: usize = 3000;

/// The first `SEEDS` seeds of `campaign` whose runs are over plain TCP.
fn plain_seeds(campaign: Campaign) -> impl Iterator<Item = u64> {
    (0..).filter(move |&s| !campaign.protected(s)).take(SEEDS)
}

/// FNV-1a over each plain seed's trace, in seed order.
fn fingerprint(campaign: Campaign) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for seed in plain_seeds(campaign) {
        assert!(
            !campaign.protected(seed),
            "{campaign:?}, seed {seed}: a run over TLS would pin rustls's version"
        );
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
        (Campaign::Usual, 0xa8a0_2dfd_2095_40d4),
        (Campaign::Resets, 0x8e32_b7a9_1a78_d9f1),
        (Campaign::Slow, 0xa2a1_a5e4_1f42_55b5),
        (Campaign::Delays, 0x073d_8483_e84b_5f10),
        (Campaign::Refusals, 0x87fe_646f_e1cf_b0a0),
        (Campaign::Area, 0xd0c2_3737_b98a_8142),
    ];
    let got: Vec<(Campaign, u64)> = want.iter().map(|&(c, _)| (c, fingerprint(c))).collect();
    assert_eq!(got, want);
}
