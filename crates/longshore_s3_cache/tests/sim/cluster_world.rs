// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A simulated cluster (`world`): nodes that find each other by a name,
//! clients that route and clients that do not, nodes added and removed,
//! and a client cut off from a node while it writes.

use crate::front::{body, get, split};
use crate::rig::MS;
use crate::world::{ip, own, shared, World, BODY, DEADLINE, NODES, STARTED};
use longshore_common::io::Io;
use longshore_common::sim::Faults;
use std::net::SocketAddr;

/// `key-<n>` for `n` below `keys`, each at the origin with its own bytes.
fn seeded(w: &mut World, keys: usize) -> Vec<String> {
    (0..keys)
        .map(|n| {
            let key = format!("key-{n}");
            let _: Option<&[u8]> = w
                .origin
                .store_object(&format!("/{key}"), &body(n as u8, BODY));
            key
        })
        .collect()
}

/// Reads at every node and relays between them, over every node.
fn totals(w: &World) -> (u64, u64) {
    w.nodes.iter().fold((0, 0), |(r, h), n| {
        let c = n.cache.counts();
        (r + c.reads(), h + c.hopped())
    })
}

#[test]
fn nodes_find_each_other_by_name_and_every_client_reads_correctly() {
    let mut w = World::new(1, Faults::NONE);
    let keys = seeded(&mut w, 12);
    w.wait(800 * MS);
    let all: Vec<String> = (0..STARTED).map(|k| format!("node-{k}")).collect();
    for k in 0..STARTED {
        assert_eq!(w.map_of(k), all, "node {k} knows the cluster");
    }
    // A client that routes: each key at its owner, none relayed.
    w.client_learns();
    for (n, key) in keys.iter().enumerate() {
        assert_eq!(w.fetch(key), body(n as u8, BODY), "{key}");
    }
    // A node counts a read once its last send has completed.
    w.wait(50 * MS);
    let (reads, relayed) = totals(&w);
    assert_eq!((reads, relayed), (keys.len() as u64, 0));
    // A client that does not: any node, relayed to the owner.
    for (n, key) in keys.iter().enumerate().take(4) {
        let at = SocketAddr::from((ip(n % STARTED), 9000));
        w.peers[n].start(&mut w.io, at, &get(key, ""), 1 << 20);
    }
    w.wait(500 * MS);
    for n in 0..4 {
        let got = w.peers[n].received(&mut w.io).to_vec();
        let (head, read) = split(&got);
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert_eq!(read, &body(n as u8, BODY)[..]);
    }
    assert!(totals(&w).1 > 0, "a request at the wrong node is relayed");
    let failed: u64 = w.nodes.iter().map(|n| n.cache.counts().hops_failed()).sum();
    assert_eq!(failed, 0, "no relay failed");
}

#[test]
fn a_node_added_takes_its_keys_and_one_removed_gives_them_up() {
    let mut w = World::new(2, Faults::NONE);
    let keys = seeded(&mut w, 16);
    w.wait(800 * MS);
    // Added: started, and in the name's records.
    let added = NODES - 1;
    w.start_node(added);
    w.names.records.push(ip(added));
    w.wait(800 * MS);
    let all: Vec<String> = (0..NODES).map(|k| format!("node-{k}")).collect();
    assert_eq!(w.map_of(0), all, "found at the next resolution");
    w.client_learns();
    for (n, key) in keys.iter().enumerate() {
        assert_eq!(w.fetch(key), body(n as u8, BODY), "{key}");
    }
    w.wait(50 * MS);
    let theirs = keys.iter().filter(|k| w.owner(k) == added).count() as u64;
    assert!(theirs > 0, "the node added owns some keys");
    assert_eq!(w.nodes[added].cache.counts().reads(), theirs);
    // Removed: out of the records, then stopped.
    let gone = 1;
    w.names.records.retain(|a| *a != ip(gone));
    w.wait(800 * MS);
    w.stop_node(gone);
    w.wait(200 * MS);
    assert!(!w.map_of(0).contains(&format!("node-{gone}")));
    w.client_learns();
    for (n, key) in keys.iter().enumerate() {
        assert_eq!(
            w.fetch(key),
            body(n as u8, BODY),
            "{key} once node {gone} left"
        );
        assert_ne!(w.owner(key), gone);
    }
}

#[test]
fn a_client_cut_off_from_an_owner_goes_to_the_origin_and_tells_it_afterwards() {
    let mut w = World::new(3, Faults::NONE);
    let keys = seeded(&mut w, 12);
    w.wait(800 * MS);
    w.client_learns();
    let key = keys[0].clone();
    let owner = w.owner(&key);
    // Read through the owner once: it holds the old bytes.
    assert_eq!(w.fetch(&key), body(0, BODY));
    w.wait(50 * MS);
    let reads = w.nodes[owner].cache.counts().reads();
    // The client cut off from its owner.
    let (socks, addr) = (w.client_socks.clone(), SocketAddr::from((ip(owner), 9100)));
    w.io.cut(socks, addr);
    let asked = w.io.now_ns();
    assert_eq!(w.fetch(&key), body(0, BODY), "read at the origin");
    assert!(w.io.now_ns() - asked >= DEADLINE, "after the deadline");
    let fresh = body(99, BODY);
    w.store(&key, &fresh);
    assert_eq!(
        w.worker.route().unwrap().untold(),
        1,
        "written around its owner"
    );
    assert_eq!(w.fetch(&key), fresh, "read at the origin while untold");
    w.wait(50 * MS);
    assert_eq!(
        w.nodes[owner].cache.counts().reads(),
        reads,
        "the owner was not asked"
    );
    // Joined again: the owner is told, and serves the new bytes.
    w.io.heal();
    // A notice sent while cut off waits out its deadline; the next goes.
    w.wait(2 * DEADLINE);
    assert_eq!(w.worker.route().unwrap().untold(), 0, "told");
    assert_eq!(
        w.fetch(&key),
        fresh,
        "through the owner, which forgot the old"
    );
    assert_eq!(w.nodes[owner].cache.counts().notices(), 1);
}

#[test]
fn a_cluster_under_network_faults_reads_correctly_or_not_at_all() {
    let faults = Faults::NONE
        .with_short_send(100_000)
        .with_partial_recv(100_000)
        .with_delay(50_000);
    for seed in 0..8 {
        let mut w = World::new(10 + seed, faults);
        let keys = seeded(&mut w, 8);
        w.wait(1_000 * MS);
        w.client_learns();
        for (n, key) in keys.iter().enumerate() {
            assert_eq!(w.fetch(key), body(n as u8, BODY), "seed {seed} {key}");
        }
    }
}

#[test]
fn nodes_whose_maps_differ_for_a_while_still_answer_every_read_correctly() {
    let mut w = World::new(4, Faults::NONE);
    let keys = seeded(&mut w, 12);
    w.wait(800 * MS);
    // Node 0 cut off from node 2: node 0 leaves it out, the others not.
    let socks = w.nodes[0].socks.clone();
    w.io.cut(socks.clone(), shared(2));
    w.io.cut(socks, own(2));
    w.wait(800 * MS);
    assert_eq!(w.map_of(0), ["node-0", "node-1"]);
    assert_eq!(w.map_of(1), ["node-0", "node-1", "node-2"]);
    // Plain clients at every node: each read answered with its bytes.
    for (n, key) in keys.iter().enumerate().take(4) {
        let at = SocketAddr::from((ip(n % STARTED), 9000));
        w.peers[n].start(&mut w.io, at, &get(key, ""), 1 << 20);
    }
    w.wait(1_000 * MS);
    for n in 0..4 {
        let got = w.peers[n].received(&mut w.io).to_vec();
        let (head, read) = split(&got);
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        assert_eq!(read, &body(n as u8, BODY)[..], "key-{n}");
    }
    // Joined again: one map.
    w.io.heal();
    w.wait(800 * MS);
    assert_eq!(w.map_of(0), w.map_of(1));
}
