// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A question already on its way, and the reads that come after it.
//! Under `validate`, a read that starts after the object was stored anew
//! around the cache takes no answer of a question asked before it came:
//! raced by seed, it is always the new object. Under `ttl`, a path's
//! period counts from when the question that confirmed it was sent.

use crate::front::{body, get, split, Front, Plan};
use crate::writes::ok_head;
use longshore_common::io::Io;
use longshore_common::sim::Faults;
use longshore_s3_cache::store::Path;

/// The seeds the campaign runs.
const SEEDS: u64 = 64;
/// Steps an exchange may take.
const STEPS: u32 = 200_000;
/// The object's length.
const LEN: usize = 300;

/// A front of three clients keeping everything under `modes`, on a
/// network that holds back and reorders by `seed`, or a quiet one.
fn front(modes: &'static str, seed: Option<u64>) -> Front {
    let mut plan = Plan::new(3, 8);
    plan.modes = Some(modes);
    plan.fills = plan.fills.with_attempts(1);
    if let Some(seed) = seed {
        plan.seed = seed;
        plan.faults = Faults::NONE.with_delay(300_000).with_reorder(300_000);
    }
    Front::new(plan)
}

/// Step until `done` holds, or fail.
fn until(f: &mut Front, mut done: impl FnMut(&Front) -> bool) {
    for _ in 0..STEPS {
        if done(f) {
            return;
        }
        f.steps(1);
    }
    panic!("not done in {STEPS} steps: {:?}", f.peers);
}

/// Client `i` starts a GET of `k`, the whole answer `etag`'s.
fn start(f: &mut Front, i: usize, etag: &str) {
    f.start(i, &get("k", ""), ok_head(LEN, etag).len() + LEN);
}

#[test]
fn under_validate_a_read_after_a_change_takes_no_answer_asked_before_it() {
    let mut met = 0;
    for seed in 1..=SEEDS {
        let mut f = front("0: validate\n", Some(seed));
        let (old, new) = (body(1, LEN), body(2, LEN));
        let first = f.put("k", &old);
        // Known to the cache, its block in memory.
        start(&mut f, 0, &first);
        until(&mut f, |f| f.peers[0].end.is_some());
        // A hit, whose question the origin has taken; the object stored
        // anew around the cache while the answer may be on its way; and a
        // read that starts after.
        let before = f.server.requests();
        start(&mut f, 1, &first);
        until(&mut f, |f| f.server.requests() > before);
        let second = f.put("k", &new);
        start(&mut f, 2, &second);
        let mut both = false;
        until(&mut f, |f| {
            both |= f.cache.fills().waiting() == 2;
            f.peers[1].end.is_some() && f.peers[2].end.is_some()
        });
        let got = f.received(2);
        assert_eq!(split(&got).1, &new[..], "seed {seed}");
        met += u64::from(both);
    }
    assert!(met > 0, "no read came while a question was on its way");
}

#[test]
fn under_ttl_the_period_counts_from_when_the_question_was_sent() {
    let mut f = front("0: ttl=10s\n", None);
    let etag = f.put("k", &body(1, LEN));
    start(&mut f, 0, &etag);
    until(&mut f, |f| f.cache.fills().counts().sights() == 1);
    let sent = f.io.now_ns();
    until(&mut f, |f| f.peers[0].end.is_some());
    assert!(f.io.now_ns() > sent, "the answer came later");
    let known = f.cache.store().known(Path::new(0, b"k"));
    assert_eq!(known.map(|known| known.confirmed_ns()), Some(sent));
}
