// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The modes allocate nothing: a hit under each, a confirmation under
//! `ttl` and `validate`, a read relayed without caching, a write and the
//! read after it under `through`, and a notice, all under the guard once
//! the front is built.

use crate::front::{body, call, get, Front, Plan, BLOCK};
use crate::rig::MS;
use longshore_common::io::alloc_guard::sealed;

#[test]
fn hits_under_every_mode_and_reads_relayed_allocate_nothing() {
    let mut plan = Plan::new(16, 8);
    plan.modes = Some("0:i/ immutable\n0:t/ through\n0:l/ ttl=1s\n0:v/ validate\n");
    let mut f = Front::new(plan);
    let len = 2 * BLOCK as usize + 7;
    let keys = ["i/k", "t/k", "l/k", "v/k", "none/k"];
    for key in keys {
        let _: String = f.put(key, &body(1, len));
    }
    let requests: Vec<Vec<u8>> = keys.iter().map(|key| get(key, "")).collect();
    let (write, notice) = (
        call("PUT", "t/k", "", &body(2, 100)),
        call("POST", "i/k?x-longshore-notice", "", b""),
    );
    let served = sealed(|| {
        // Each read twice: a miss and a hit, or relayed twice; then past
        // the period, `ttl` confirms.
        for (n, request) in requests.iter().chain(requests.iter()).enumerate() {
            f.start(n, request, 1 << 20);
            f.wait(500 * MS);
        }
        f.wait(1_000 * MS);
        f.start(10, &requests[2], 1 << 20);
        f.start(11, &write, 1 << 20);
        f.wait(500 * MS);
        f.start(12, &requests[1], 1 << 20);
        f.start(13, &notice, 1 << 20);
        f.wait(3_000 * MS);
        f.peers.iter().take(14).all(|p| p.end.is_some())
    });
    assert!(served, "{:?}", f.peers);
    let counts = f.cache.counts();
    assert!(counts.memory_hits() >= 4, "{counts:?}");
    assert_eq!((counts.passed(), counts.notices()), (2, 1));
    assert!(f.cache.fills().counts().confirms() >= 2);
}
