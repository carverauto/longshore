// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Seeded faults: sends taken short, receives cut, delays, resets and
//! refused connects. Whatever the network does, a client reads the cache's
//! answers whole and in order or a prefix of them, and the cache ends with
//! nothing held.

use crate::peer::End;
use crate::rig::{Rig, DENIED, GET};
use longshore_common::sim::Faults;

const CLIENTS: usize = 4;
const REQUESTS: usize = 3;

/// Four clients of three requests each on a cache of three connections.
fn campaign(seed: u64, faults: Faults) -> Rig {
    let mut rig = Rig::seeded(seed, faults, CLIENTS as u32, 3);
    let requests = [GET; REQUESTS].concat();
    for i in 0..CLIENTS {
        rig.start(i, &requests, REQUESTS * DENIED.len());
    }
    rig.run(20_000);
    for _ in 0..2_000 {
        if rig.cache.open() == 0 {
            break;
        }
        assert!(rig.step(), "seed {seed}");
    }
    assert_eq!(rig.cache.open(), 0, "seed {seed}: connections left open");
    assert_eq!((rig.broken, rig.unowned), (None, 0), "seed {seed}");
    let counts = rig.cache.counts();
    assert_eq!(counts.accepted(), counts.closed(), "seed {seed}");
    assert_eq!((counts.stray(), counts.bad()), (0, 0), "seed {seed}");
    assert!(counts.refused() <= counts.requests(), "seed {seed}");
    rig
}

#[test]
fn faults_that_break_nothing_lose_nothing() {
    let faults = Faults::NONE
        .with_short_send(200_000)
        .with_partial_recv(200_000)
        .with_delay(100_000);
    let whole = DENIED.repeat(REQUESTS);
    for seed in 0..300 {
        let mut rig = campaign(seed, faults);
        for i in 0..CLIENTS {
            assert_eq!(rig.peers[i].end, Some(End::Whole), "seed {seed} client {i}");
            assert_eq!(rig.received(i), whole.as_bytes(), "seed {seed} client {i}");
        }
        let counts = rig.cache.counts();
        let all = (CLIENTS * REQUESTS) as u64;
        assert_eq!(
            (counts.requests(), counts.refused()),
            (all, all),
            "seed {seed}"
        );
        assert_eq!(counts.accepted(), CLIENTS as u64, "seed {seed}");
    }
}

#[test]
fn faults_that_break_connections_never_corrupt_an_answer() {
    let faults = Faults::NONE
        .with_short_send(100_000)
        .with_partial_recv(100_000)
        .with_delay(50_000)
        .with_reset(20_000)
        .with_connect_refused(50_000);
    let whole = DENIED.repeat(REQUESTS);
    let (mut broken, mut served) = (0, 0);
    for seed in 0..500 {
        let mut rig = campaign(seed, faults);
        for i in 0..CLIENTS {
            let got = rig.received(i);
            assert!(whole.as_bytes().starts_with(&got), "seed {seed} client {i}");
            match rig.peers[i].end {
                Some(End::Whole) => {
                    assert_eq!(got.len(), whole.len(), "seed {seed} client {i}");
                    served += 1;
                }
                Some(End::Failed(_) | End::Finished) => broken += 1,
                None => panic!("seed {seed}: client {i} never ended"),
            }
        }
    }
    // The campaign does what it is for: both happen, and often.
    assert!(
        broken > 100 && served > 1_000,
        "{broken} broken, {served} served"
    );
}
