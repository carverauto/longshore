// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reads allocate nothing: misses fetched from the origin, hits from
//! memory and from disk, ranges, refusals and clients cut off at a bound,
//! all under the guard once the front is built.

use crate::front::{body, get, Front, Plan, BLOCK};
use crate::peer::End;
use crate::rig::{ADDR, MS};
use longshore_common::io::alloc_guard::sealed;
use longshore_common::sim::Faults;

#[test]
fn misses_and_hits_allocate_nothing() {
    let mut plan = Plan::new(4, 4);
    plan.store = plan.store.with_disk(8, 1);
    plan.window = 2;
    let mut f = Front::new(plan);
    f.disk_ready();
    let len = 3 * BLOCK as usize + 99;
    let _: String = f.put("obj", &body(4, len));
    let whole = get("obj", "");
    let range = get("obj", "Range: bytes=70000-140000\r\n");
    let missing = get("none", "");
    let served = sealed(|| {
        // A miss of every block, the same again from memory and disk, a
        // range, and a 404.
        for (i, request) in [&whole, &whole, &range, &missing].into_iter().enumerate() {
            f.start(i, request, 1 << 20);
            f.wait(1_000 * MS);
        }
        // Each is closed at the head's bound behind its answer.
        f.wait(3_000 * MS);
        f.peers.iter().all(|p| p.end.is_some())
    });
    assert!(served, "{:?}", f.peers);
    let counts = f.cache.counts();
    assert!(counts.misses() >= 4 && counts.memory_hits() + counts.disk_hits() >= 4);
    // The 404 too: the origin's own answer, the read sent on whole.
    assert_eq!((counts.reads(), counts.passed()), (4, 1));
}

#[test]
fn reads_under_faults_and_a_stalled_client_allocate_nothing() {
    let mut plan = Plan::new(3, 8);
    plan.faults = Faults::NONE
        .with_short_send(200_000)
        .with_partial_recv(200_000)
        .with_delay(100_000);
    let mut f = Front::new(plan);
    let len = 4 * BLOCK as usize;
    let _: String = f.put("obj", &body(6, len));
    let request = get("obj", "");
    let served = sealed(|| {
        f.peers[0].start_stalling(&mut f.io, ADDR, &request, 1_000);
        f.start(1, &request, 1 << 20);
        f.start(2, &request, 1 << 20);
        f.wait(5_000 * MS);
        f.peers[1].end.is_some() && f.peers[2].end.is_some() && f.cache.open() == 0
    });
    assert!(served, "{:?}", f.peers);
    assert_eq!(
        f.peers[1].end,
        Some(End::Finished),
        "closed at the head's bound"
    );
    assert_eq!(f.cache.counts().timed_out(), 3);
}
