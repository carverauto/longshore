// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Serving over TLS allocates nothing but its handshakes: once the
//! stage is built, clients handshake, read a miss, a hit, a range and a
//! refusal pipelined, and one is cut off at the bound, all under the
//! guard. A handshake runs inside the one allowed exception, rustls's.

use crate::front::{body, get, Plan, BLOCK};
use crate::peer::End;
use crate::rig::MS;
use crate::stage::Stage;
use longshore_common::io::alloc_guard::sealed;

#[test]
fn reads_over_tls_allocate_nothing_after_their_handshakes() {
    let mut s = Stage::new(Plan::new(3, 8), true);
    // Two of it and more, pipelined, fit what a client receives into.
    let len = BLOCK as usize + 99;
    let bytes = body(5, len);
    let _: String = s.put("obj", &bytes);
    let whole = get("obj", "");
    let pipelined = [
        get("obj", ""),
        get("obj", "Range: bytes=1000-30000\r\n"),
        get("none", ""),
        get("obj", ""),
    ]
    .concat();
    let served = sealed(|| {
        s.start(0, &whole, 1 << 20);
        s.wait(1_000 * MS);
        s.start(1, &pipelined, 1 << 20);
        s.start_stalling(2, &whole, 1_000);
        // Each is closed at a bound behind its answers.
        s.wait(5_000 * MS);
        let ended = s.clients[..2].iter().all(|c| c.end().is_some());
        ended && s.clients[2].stalled() && s.cache.open() == 0
    });
    assert!(served, "{:?}", s.broken);
    assert_eq!(s.clients[0].end(), Some(End::Finished), "closed when idle");
    assert!(s.received(0).ends_with(&bytes));
    assert!(s.received(1).ends_with(&bytes));
    let counts = s.cache.counts();
    assert_eq!((counts.handshakes(), counts.tls_failed()), (3, 0));
    assert_eq!(counts.timed_out(), 3, "two idle and one stalled");
    assert!(s.let_go(&["obj"]));
}
