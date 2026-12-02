// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Requests for a key another shard owns, relayed to it: over TCP to
//! another node, over a Unix-domain socket to another core of the same
//! node, and answered 503 when the owner cannot be reached.

use crate::front::{body, call, get, split, Front, Plan, BLOCK};
use crate::rig::{ADDR, MS, ORIGIN_ADDR};
use crate::writes::ask;
use longshore_s3::shards::{Node, Shards};
use longshore_s3_cache::membership::Membership;
use std::net::SocketAddr;
use std::sync::Arc;

/// The directory of the node's cores' sockets.
const DIR: &str = "/run/longshore";

/// Whether a request head is one without the relay's mark.
fn unmarked(_: &[u8], _: &[u8], head: &[u8], _: &longshore_http_client::head::Fields) -> bool {
    !head
        .windows(15)
        .any(|w| w.eq_ignore_ascii_case(b"x-longshore-hop"))
}

/// A front that is a shard, with `conns` connections for its clients and
/// those relayed to it.
fn shard(peers: u32, conns: u32) -> Front {
    let mut plan = Plan::new(peers, 16);
    (plan.conns, plan.shards) = (conns, true);
    Front::new(plan)
}

/// Make the front core `core` of `own` in a cluster of `nodes`.
fn join(f: &mut Front, own: Node, core: u16, nodes: &[Node]) -> Shards {
    let map = nodes
        .iter()
        .try_fold(Shards::new(), |m, n| m.with(*n))
        .expect("a map");
    let membership = Arc::new(Membership::new());
    assert!(membership.publish(&map));
    f.cache.join(own, core, membership);
    map
}

/// The first key `key-<n>` whose owner in `map` is core `core` of the
/// node named `name`.
fn owned_by(map: &Shards, name: &[u8], core: u16) -> String {
    (0..1_000)
        .map(|n| format!("key-{n}"))
        .find(|key| {
            let owner = map.owner(b"bucket", key.as_bytes()).unwrap();
            map.node(owner.node).unwrap().name() == name && owner.core == core
        })
        .expect("a key it owns")
}

#[test]
fn a_read_another_node_owns_is_answered_by_it_and_kept_nowhere_here() {
    let mut f = shard(1, 1);
    // The other node is the origin itself: it answers as an owner would.
    let own = Node::new(b"cache-0", None, &[ADDR.port()]).unwrap();
    let other = Node::new(b"cache-1", Some(ORIGIN_ADDR.ip()), &[ORIGIN_ADDR.port()]).unwrap();
    let map = join(&mut f, own, 0, &[own, other]);
    let key = owned_by(&map, b"cache-1", 0);
    let bytes = body(7, 3 * BLOCK as usize + 100);
    let _: String = f.put(&format!("bucket/{key}"), &bytes);
    let (head, got) = ask(&mut f, 0, &get(&key, ""));
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(got, bytes, "the owner's body, whole");
    let counts = f.cache.counts();
    assert_eq!((counts.hopped(), counts.hops_failed()), (1, 0));
    assert_eq!(counts.misses(), 0, "nothing fetched here");
    assert!(f.let_go(&[]), "nothing kept, every chunk free");
}

#[test]
fn an_owner_that_cannot_be_reached_is_answered_503_and_the_connection_kept() {
    let mut f = shard(1, 1);
    let gone: SocketAddr = "192.0.2.99:9000".parse().unwrap();
    let own = Node::new(b"cache-0", None, &[ADDR.port()]).unwrap();
    let other = Node::new(b"cache-1", Some(gone.ip()), &[gone.port()]).unwrap();
    let map = join(&mut f, own, 0, &[own, other]);
    let theirs = owned_by(&map, b"cache-1", 0);
    let ours = owned_by(&map, b"cache-0", 0);
    let bytes = body(3, 100);
    let _: String = f.put(&ours, &bytes);
    // Both on one connection: the second after the first's 503.
    let both = [get(&theirs, ""), get(&ours, "")].concat();
    f.start(0, &both, 1 << 20);
    f.wait(1_000 * MS);
    let got = f.received(0);
    let (head, rest) = split(&got);
    assert!(
        head.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
        "{head}"
    );
    let at = rest
        .windows(17)
        .position(|w| w == b"HTTP/1.1 200 OK\r\n")
        .expect("the next request answered on the same connection");
    let (_, second) = split(&rest[at..]);
    assert_eq!(second, bytes);
    let counts = f.cache.counts();
    assert_eq!((counts.hopped(), counts.hops_failed()), (1, 1));
    assert!(f.let_go(&[&ours]), "every chunk free");
}

#[test]
fn a_read_another_core_owns_goes_over_its_unix_domain_socket() {
    // Two connections: the client's, and the relay's as it arrives.
    let mut f = shard(1, 2);
    let own = Node::new(b"cache-0", None, &[ADDR.port(), ADDR.port() + 1]).unwrap();
    let map = join(&mut f, own, 0, &[own]);
    f.cache.with_unix_dir(DIR);
    // Core 1's socket is this cache's own: the relay comes back to it,
    // marked, and is served here without being kept, as at a shard whose
    // map differs.
    f.cache
        .listen_unix(&mut f.io, &format!("{DIR}/longshore-1.sock"))
        .expect("listening");
    let key = owned_by(&map, b"cache-0", 1);
    let bytes = body(9, 2 * BLOCK as usize);
    let _: String = f.put(&key, &bytes);
    let (head, got) = ask(&mut f, 0, &get(&key, ""));
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(got, bytes);
    let counts = f.cache.counts();
    assert_eq!((counts.hopped(), counts.hops_failed()), (1, 0));
    assert_eq!(
        counts.passed(),
        1,
        "read where it is not owned, kept nowhere"
    );
    assert!(f.let_go(&[&key]), "every chunk free");
}

#[test]
fn a_put_longer_than_a_block_is_relayed_to_its_owner_whole() {
    let mut f = shard(1, 2);
    let own = Node::new(b"cache-0", None, &[ADDR.port(), ADDR.port() + 1]).unwrap();
    let map = join(&mut f, own, 0, &[own]);
    f.cache.with_unix_dir(DIR);
    f.cache
        .listen_unix(&mut f.io, &format!("{DIR}/longshore-1.sock"))
        .expect("listening");
    // The origin refuses a request that carries the mark: it stays in
    // the cluster.
    f.server.verify_requests(unmarked);
    let key = owned_by(&map, b"cache-0", 1);
    let bytes = body(5, 3 * BLOCK as usize + 17);
    let (head, _) = ask(&mut f, 0, &call("PUT", &key, "", &bytes));
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(
        f.server.object(&format!("/{key}")),
        Some(&bytes[..]),
        "the origin holds the body whole"
    );
    assert_eq!(f.cache.counts().hopped(), 1);
    assert!(f.let_go(&[&key]), "every chunk free");
}

/// A shard whose clients' requests for `key`, owned by its other core,
/// go over its own Unix-domain socket and come back to it, on `seed`'s
/// network with `faults`: its key.
fn looped(seed: u64, faults: longshore_common::sim::Faults) -> (Front, String) {
    let mut plan = Plan::new(2, 16);
    (plan.conns, plan.shards, plan.seed, plan.faults) = (4, true, seed, faults);
    let mut f = Front::new(plan);
    let own = Node::new(b"cache-0", None, &[ADDR.port(), ADDR.port() + 1]).unwrap();
    let map = join(&mut f, own, 0, &[own]);
    f.cache.with_unix_dir(DIR);
    f.cache
        .listen_unix(&mut f.io, &format!("{DIR}/longshore-1.sock"))
        .expect("listening");
    let key = owned_by(&map, b"cache-0", 1);
    (f, key)
}

/// Step `f` until its clients are done and every connection and relay
/// has ended; then whether its books agree and nothing is held.
fn settle(f: &mut Front, seed: u64, key: &str) {
    f.run(40_000);
    for _ in 0..4_000 {
        if f.cache.open() == 0 && f.cache.at_rest() {
            break;
        }
        f.step();
    }
    assert_eq!((f.broken, f.unowned), (None, 0), "seed {seed}");
    assert_eq!(f.cache.counts().stray(), 0, "seed {seed}");
    assert!(f.let_go(&[key]), "seed {seed}: every chunk free");
}

#[test]
fn relays_through_faults_that_break_nothing_lose_nothing() {
    use crate::peer::End;
    let faults = longshore_common::sim::Faults::NONE
        .with_short_send(200_000)
        .with_partial_recv(200_000)
        .with_delay(100_000);
    for seed in 0..60 {
        let (mut f, key) = looped(seed, faults);
        let bytes = body(seed as u8, 2 * BLOCK as usize + 33);
        let _: String = f.put(&key, &bytes);
        f.start(0, &get(&key, ""), 1 << 20);
        let put = body(seed as u8 ^ 0x55, BLOCK as usize + 99);
        f.start(1, &call("PUT", &format!("{key}-w"), "", &put), 1 << 20);
        settle(&mut f, seed, &key);
        for (i, peer) in f.peers.iter().enumerate() {
            assert_ne!(peer.end, Some(End::Failed(0)), "seed {seed} client {i}");
        }
        let got = f.received(0);
        let (head, read) = split(&got);
        assert!(
            head.starts_with("HTTP/1.1 200 OK\r\n"),
            "seed {seed}: {head}"
        );
        assert_eq!(read, bytes, "seed {seed}");
        let wrote = f.received(1);
        let (answer, _) = split(&wrote);
        assert!(
            answer.starts_with("HTTP/1.1 200 OK\r\n"),
            "seed {seed}: {answer}"
        );
        assert_eq!(
            f.server.object(&format!("/{key}-w")),
            Some(&put[..]),
            "seed {seed}"
        );
    }
}

#[test]
fn relays_through_resets_corrupt_nothing_and_hold_nothing() {
    let faults = longshore_common::sim::Faults::NONE
        .with_short_send(100_000)
        .with_partial_recv(100_000)
        .with_delay(50_000)
        .with_reset(20_000)
        .with_connect_refused(50_000);
    let (mut whole, mut failed) = (0, 0);
    for seed in 0..300 {
        let (mut f, key) = looped(seed, faults);
        let bytes = body(seed as u8, 2 * BLOCK as usize + 33);
        let _: String = f.put(&key, &bytes);
        f.start(0, &get(&key, ""), 1 << 20);
        f.start(1, &get(&key, ""), 1 << 20);
        settle(&mut f, seed, &key);
        for i in 0..2 {
            let got = f.received(i);
            let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let (head, read) = (String::from_utf8_lossy(&got[..end]), &got[end + 4..]);
            if head.starts_with("HTTP/1.1 200 OK\r\n") {
                assert!(bytes.starts_with(read), "seed {seed} client {i}: a prefix");
                whole += usize::from(read.len() == bytes.len());
            } else {
                assert!(
                    head.starts_with("HTTP/1.1 503 "),
                    "seed {seed} client {i}: {head}"
                );
                failed += 1;
            }
        }
    }
    assert!(
        whole > 100 && failed > 0,
        "both seen: {whole} whole, {failed} refused"
    );
}

#[test]
fn a_shard_serves_on_the_node_s_shared_port_too() {
    // A slot for each listener's accept in flight.
    let mut f = shard(1, 3);
    let shared: SocketAddr = "192.0.2.9:8000".parse().unwrap();
    assert_eq!(f.cache.listen_shared(&mut f.io, shared).unwrap(), shared);
    let bytes = body(2, 100);
    let _: String = f.put("k", &bytes);
    f.peers[0].start(&mut f.io, shared, &get("k", ""), 1 << 20);
    f.wait(1_000 * MS);
    let got = f.received(0);
    let (head, read) = split(&got);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(read, bytes);
    assert!(f.let_go(&["k"]), "every chunk free");
}

#[test]
fn a_cache_that_is_no_shard_listens_only_where_it_is_told() {
    let mut f = Front::new(Plan::new(1, 4));
    let shared: SocketAddr = "192.0.2.9:8000".parse().unwrap();
    let kind = |r: std::io::Result<()>| r.unwrap_err().kind();
    assert_eq!(
        kind(f.cache.listen_shared(&mut f.io, shared).map(|_| ())),
        std::io::ErrorKind::Unsupported
    );
    assert_eq!(
        kind(f.cache.listen_unix(&mut f.io, "/run/x.sock")),
        std::io::ErrorKind::Unsupported
    );
}
