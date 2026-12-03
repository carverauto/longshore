// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A shard that serves TLS: a request for a key another core of its node
//! owns goes over that core's Unix-domain socket in the clear, as it never
//! leaves the node, and its answer is the same over TLS as in the clear;
//! one for a key another node owns is answered 503 and never sent on in
//! the clear.

use crate::front::{body, get, split, Plan, BLOCK};
use crate::rig::{ADDR, ORIGIN_ADDR};
use crate::serving::{ask, both};
use crate::stage::Stage;
use longshore_s3::shards::{Node, Shards};
use longshore_s3_cache::membership::Membership;
use std::sync::Arc;

const DIR: &str = "/run/longshore";

/// The first key `key-<n>` that core `core` of `name` owns in `map`.
fn owned_by(map: &Shards, name: &[u8], core: u16) -> String {
    (0..1_000)
        .map(|n| format!("key-{n}"))
        .find(|key| {
            let owner = map.owner(b"bucket", key.as_bytes()).unwrap();
            map.node(owner.node).unwrap().name() == name && owner.core == core
        })
        .expect("a key it owns")
}

/// The map of a node `cache-0` of two cores and a node `cache-1` at the
/// origin's address.
fn map() -> (Node, Shards) {
    let own = Node::new(b"cache-0", None, &[ADDR.port(), ADDR.port() + 1]).unwrap();
    let other = Node::new(b"cache-1", Some(ORIGIN_ADDR.ip()), &[ORIGIN_ADDR.port()]).unwrap();
    let map = Shards::new().with(own).and_then(|m| m.with(other)).unwrap();
    (own, map)
}

/// Make the stage's cache core 0 of `own` in `map`, with its other
/// core's socket its own.
fn joined(s: &mut Stage, own: Node, map: &Shards) {
    let membership = Arc::new(Membership::new());
    assert!(membership.publish(map));
    s.cache.join(own, 0, membership);
    s.cache.with_unix_dir(DIR);
    s.cache
        .listen_unix(&mut s.io, &format!("{DIR}/longshore-1.sock"))
        .expect("listening");
}

/// A shard of `peers` clients and room for the relays they cause.
fn plan(peers: u32) -> Plan {
    let mut plan = Plan::new(peers, 16);
    (plan.conns, plan.shards) = (peers + 1, true);
    plan
}

#[test]
fn a_relay_within_the_node_is_the_same_over_tls() {
    let (own, map) = map();
    let ours = owned_by(&map, b"cache-0", 1);
    let bytes = body(3, 2 * BLOCK as usize + 5);
    let (got, counts) = both(plan(1), |s| {
        joined(s, own, &map);
        let _: String = s.put(&ours, &bytes);
        ask(s, 0, &get(&ours, ""));
        assert!(s.let_go(&[&ours]), "every chunk let go of");
    });
    let (head, read) = split(&got[0]);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(read, &bytes[..]);
    assert_eq!((counts[0].hopped(), counts[1].hopped()), (1, 1));
}

#[test]
fn a_relay_beyond_the_node_is_refused_over_tls_not_sent_in_the_clear() {
    let (own, map) = map();
    let theirs = owned_by(&map, b"cache-1", 0);
    let mut s = Stage::new(plan(1), true);
    joined(&mut s, own, &map);
    let _: String = s.put(&format!("bucket/{theirs}"), &body(4, 100));
    ask(&mut s, 0, &get(&theirs, ""));
    let got = s.received(0);
    let (head, _) = split(&got);
    assert!(
        head.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
        "{head}"
    );
    let counts = s.cache.counts();
    assert_eq!(
        (counts.hopped(), counts.requests()),
        (0, 1),
        "nothing relayed"
    );
    assert_eq!(s.server.requests(), 0, "nothing reached the other node");
}
