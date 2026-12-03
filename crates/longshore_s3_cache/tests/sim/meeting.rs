// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A write through the cache and the reads of its key, raced by seed on
//! a network that holds operations back and reorders them: a read that
//! starts after a write was answered returns that write's bytes, never
//! the object before it, whatever was in flight when the write landed;
//! and two writes of one key at the origin together leave the cache
//! holding nothing the origin does not. (A first sight answered with the
//! object before a write, and handed to the cache after the write's
//! answer, is an order these seeds do not reach: `tests/fill/spoiling.rs`
//! places it by hand.)

use crate::front::{body, call, get, split, Front, Plan};
use crate::peer::End;
use crate::writes::{ok_head, STORED};
use longshore_common::sim::Faults;

/// The seeds each campaign runs.
const SEEDS: u64 = 64;
/// Steps a campaign's exchange may take.
const STEPS: u32 = 200_000;

/// A front of four clients keeping everything `through` on a network
/// that holds back and reorders, by `seed`.
fn front(seed: u64) -> Front {
    let mut plan = Plan::new(4, 8);
    plan.modes = Some("0: through\n");
    plan.seed = seed;
    plan.faults = Faults::NONE.with_delay(300_000).with_reorder(300_000);
    Front::new(plan)
}

/// Step until client `i` is done.
fn until_done(f: &mut Front, i: usize) {
    for _ in 0..STEPS {
        if f.peers[i].end.is_some() {
            return;
        }
        f.steps(1);
    }
    panic!("client {i} not done: {:?}", f.peers[i]);
}

/// Client `i` reads `k` whole, expecting `len` bytes: its bytes.
fn read(f: &mut Front, i: usize, len: usize, etag: &str) -> Vec<u8> {
    f.start(i, &get("k", ""), ok_head(len, etag).len() + len);
    until_done(f, i);
    assert_eq!(f.peers[i].end, Some(End::Whole), "{:?}", f.peers[i]);
    let got = f.received(i);
    split(&got).1.to_vec()
}

#[test]
fn a_read_after_a_write_was_answered_returns_the_write() {
    let mut passed = 0;
    for seed in 1..=SEEDS {
        let mut f = front(seed);
        let (old, new) = (body(1, 300), body(2, 300));
        let _: String = f.put("k", &old);
        // A read that does not know the path, and a write of it.
        f.start(0, &get("k", ""), 1 << 20);
        f.start(1, &call("PUT", "k", "", &new), STORED);
        until_done(&mut f, 1);
        let etag = crate::writes::etag_of(&split(&f.received(1)).0);
        assert_eq!(read(&mut f, 2, 300, &etag), new, "seed {seed}");
        assert_eq!(read(&mut f, 3, 300, &etag), new, "seed {seed}");
        passed += f.cache.counts().passed();
    }
    assert!(passed > 0, "no read met a write at the origin");
}

#[test]
fn two_writes_of_one_key_together_keep_nothing_the_origin_has_not() {
    let mut overlapped = 0;
    for seed in 1..=SEEDS {
        let mut f = front(seed);
        let (one, other) = (body(1, 300), body(2, 300));
        f.start(0, &call("PUT", "k", "", &one), STORED);
        f.start(1, &call("PUT", "k", "", &other), STORED);
        until_done(&mut f, 0);
        until_done(&mut f, 1);
        let kept = f.cache.counts().writes_kept();
        overlapped += u64::from(kept < 2);
        let at_origin = f.server.object("/k").expect("stored").to_vec();
        let etag = f.put("k", &at_origin);
        assert_eq!(read(&mut f, 2, 300, &etag), at_origin, "seed {seed}");
    }
    assert!(overlapped > 0, "no two writes were at the origin together");
}
