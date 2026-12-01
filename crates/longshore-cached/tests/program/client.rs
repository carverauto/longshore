// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The longshore client built with the node's shards: it learns the map
//! from the node, and sends each read to the core that owns its key, so
//! that no core relays one to another; and a node gone sends every read to
//! the origin.

use crate::node::{body, origin, port, shared, turn, two_ports, BODY, KEYS};
use longshore_cached::node::{Node, Note};
use longshore_cached::shard::Ended;
use longshore_common::io::posix::PosixIo;
use longshore_s3::client::{Builder, CacheSetup, Client};
use longshore_s3::creds::Credentials;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn credentials() -> Credentials {
    Credentials::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY").unwrap()
}

/// A client of the origin at `at`, through the cache whose node is `node`.
fn client(at: SocketAddr, node: SocketAddr) -> Client {
    let setup = CacheSetup::new(&[node], "bucket", "us-east-1", credentials())
        .with_every_ns(50_000_000)
        .with_deadline_ns(500_000_000);
    Builder::new("bucket.origin.test", "us-east-1", credentials())
        .address(Some(at))
        .port(at.port())
        .connections(4)
        .buffers(4)
        .buffer_size(256 * 1024)
        .operations(4)
        .cache(setup)
        .build()
        .expect("the client starts")
}

/// Fetch `key-<n>` through `client`: whether it read the origin's bytes.
fn read(client: &Client, n: usize) -> bool {
    let into = client.buffer_blocking();
    let (got, into) = client.fetch(&format!("key-{n}"), into).wait();
    got == Ok(Some(BODY)) && into.as_slice()[..BODY] == body(n, BODY)[..]
}

#[test]
fn a_client_that_knows_the_map_reads_each_key_at_its_owner() {
    let _turn = turn();
    let (at, stop_origin, origin_thread) = origin();
    let dir = std::env::temp_dir().join(format!("lsc-client-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (listen, own) = (port(), two_ports());
    let node = Node::start::<PosixIo>(shared(at, listen, own, dir.to_str().unwrap()))
        .expect("the node starts");
    let client = client(at, SocketAddr::from(([127, 0, 0, 1], listen)));
    // Until the map is learned, reads go to the origin; then to the owners.
    let since = Instant::now();
    while since.elapsed() < Duration::from_millis(500) {
        assert!(read(&client, 0));
        std::thread::sleep(Duration::from_millis(20));
    }
    for n in 0..KEYS {
        assert!(read(&client, n), "key-{n}");
    }
    node.stop();
    let mut relayed = 0;
    let mut reads = 0;
    for _ in 0..node.cores() {
        match node.next(Duration::from_secs(10)) {
            Some(Note::Ended(_, Ended::Stopped { counts, .. })) => {
                relayed += counts.hopped();
                reads += counts.reads();
            }
            other => panic!("not a stop: {other:?}"),
        }
    }
    node.join();
    assert!(reads >= KEYS as u64, "{reads} reads at the node");
    assert_eq!(relayed, 0, "every read at its owner");
    // With the node gone, the client reads from the origin, at once.
    let asked = Instant::now();
    assert!(read(&client, 1));
    assert!(asked.elapsed() < Duration::from_millis(400));
    drop(client);
    stop_origin.store(true, Ordering::Release);
    origin_thread.join().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
