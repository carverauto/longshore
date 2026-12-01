// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Two nodes of a cluster listed by address: each learns the other, a
//! key one owns is relayed to it from the other, and a node told to stop
//! announces itself as leaving first, so that the other has taken its
//! keys over before it is gone.

use crate::node::{body, get, origin, port, turn, BODY};
use longshore_cached::build::Shared;
use longshore_cached::node::{Node, Note};
use longshore_cached::shard::Ended;
use longshore_cached::start;
use longshore_common::io::posix::PosixIo;
use longshore_s3::shards::Shards;
use std::ffi::OsString;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Node `name` of the cluster of `nodes`, listening at `listen` and on its
/// own port `own`, in front of the origin at `at`.
fn node(name: &str, (listen, own): (u16, u16), nodes: &[u16], at: SocketAddr) -> Shared {
    let listed: Vec<String> = nodes.iter().map(|p| format!("127.0.0.1:{p}")).collect();
    let file = format!(
        "\
cached.name = {name}
cached.listen = 127.0.0.1:{listen}
cached.bind = 127.0.0.1
cached.port = {own}
cached.portable = true
cached.nodes = {}
cached.cluster_every = 200ms
cached.cluster_round = 100ms
cached.origin.0.bucket = bucket
cached.origin.0.host = origin.test
cached.origin.0.region = us-east-1
cached.origin.0.tls = false
cached.origin.0.address = {at}
serve.connections = 16
store.block = 64KiB
store.memory_chunks = 64
store.paths = 64
origins.connections = 4
",
        listed.join(", ")
    );
    let vars: Vec<(OsString, OsString)> = vec![
        ("AWS_ACCESS_KEY_ID".into(), "AKIDEXAMPLE".into()),
        (
            "AWS_SECRET_ACCESS_KEY".into(),
            "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
        ),
    ];
    start::shared(file.as_bytes(), &vars).expect("the node's file reads")
}

/// Wait until `node`'s map is one `whole` says it is.
fn until(node: &Node, whole: impl Fn(&Shards) -> bool) -> Shards {
    let since = Instant::now();
    loop {
        let map = node.shards();
        if whole(&map) {
            return map;
        }
        assert!(since.elapsed() < Duration::from_secs(5), "the map: {map:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The first `key-<n>` the node named `name` owns in `map`.
fn owned(map: &Shards, name: &[u8]) -> usize {
    (0..1_000)
        .find(|n| {
            let owner = map.owner(b"bucket", format!("key-{n}").as_bytes()).unwrap();
            map.node(owner.node).unwrap().name() == name
        })
        .expect("a key it owns")
}

#[test]
fn a_node_that_leaves_is_heard_leaving_before_it_stops() {
    let _turn = turn();
    let (at, stop_origin, origin_thread) = origin();
    let (a, b) = ((port(), port()), (port(), port()));
    let nodes = [a.0, b.0];
    let node_a = Node::start::<PosixIo>(node("node-a", a, &nodes, at)).expect("a starts");
    let node_b = Node::start::<PosixIo>(node("node-b", b, &nodes, at)).expect("b starts");
    let both = |m: &Shards| m.len() == 2;
    let map = until(&node_b, both);
    let _: Shards = until(&node_a, both);
    let n = owned(&map, b"node-a");
    let key = format!("key-{n}");
    // At b, a's key is relayed to a.
    let at_b = SocketAddr::from(([127, 0, 0, 1], b.1));
    let (status, read) = get(at_b, &key);
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(read == body(n, BODY));
    // a leaves: b hears it at its next round, and owns a's keys.
    node_a.leave();
    let heard = until(&node_b, |m| {
        m.nodes()
            .any(|node| node.name() == b"node-a" && node.is_leaving())
    });
    let owner = heard.owner(b"bucket", key.as_bytes()).unwrap();
    assert_eq!(heard.node(owner.node).unwrap().name(), b"node-b");
    std::thread::sleep(node_a.leave_wait());
    node_a.stop();
    match node_a.next(Duration::from_secs(10)) {
        Some(Note::Ended(0, Ended::Stopped { in_time: true, .. })) => {}
        other => panic!("a did not stop: {other:?}"),
    }
    node_a.join();
    // With a gone, b serves a's key itself.
    let (after, again) = get(at_b, &key);
    assert_eq!(after, "HTTP/1.1 200 OK", "served at b once a left");
    assert!(again == body(n, BODY));
    node_b.stop();
    let _: Option<Note> = node_b.next(Duration::from_secs(10));
    node_b.join();
    stop_origin.store(true, Ordering::Release);
    origin_thread.join().unwrap();
}
