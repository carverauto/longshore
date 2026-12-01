// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A planned stop with `store.save`: each shard saves its memory tier to
//! its disk tier within the stop's bound, and the next start serves every
//! key it held with the origin gone.

use crate::node::{body, get, origin, port, shared_with, two_ports, BODY, KEYS};
use longshore_cached::node::{Node, Note};
use longshore_cached::shard::Ended;
use longshore_common::io::posix::PosixIo;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Stop `node`: the blocks its shards saved.
fn stopped(node: Node) -> u32 {
    node.stop();
    let mut saved = 0;
    for _ in 0..node.cores() {
        match node.next(Duration::from_secs(10)) {
            Some(Note::Ended(
                _,
                Ended::Stopped {
                    saved: s,
                    in_time: true,
                    ..
                },
            )) => {
                saved += s.unwrap_or(0);
            }
            other => panic!("not a stop in time: {other:?}"),
        }
    }
    node.join();
    saved
}

#[test]
fn a_stop_saves_the_memory_tier_and_the_next_start_serves_it_with_the_origin_gone() {
    let _turn = crate::node::turn();
    let (at, stop_origin, origin_thread) = origin();
    let dir = std::env::temp_dir().join(format!("lss-{}", std::process::id()));
    let drive = dir.join("drive");
    std::fs::create_dir_all(&drive).unwrap();
    let more = format!(
        "cached.drives = {}\nstore.disk_chunks = 256\nstore.log = true\nstore.save = true\n",
        drive.display()
    );
    let (listen, own) = (port(), two_ports());
    let start = || {
        let shared = shared_with(at, (listen, own), dir.to_str().unwrap(), &more);
        Node::start::<PosixIo>(shared).expect("the node starts")
    };
    let shared_port = SocketAddr::from(([127, 0, 0, 1], listen));
    let node = start();
    for n in 0..KEYS {
        let (status, read) = get(shared_port, &format!("key-{n}"));
        assert_eq!(status, "HTTP/1.1 200 OK");
        assert!(read == body(n, BODY));
    }
    // Two blocks a key, all of them in memory.
    assert_eq!(stopped(node), 2 * KEYS as u32, "every block saved");
    stop_origin.store(true, Ordering::Release);
    origin_thread.join().unwrap();
    let restarted = start();
    let got: Vec<(String, Vec<u8>)> = (0..KEYS)
        .map(|n| get(shared_port, &format!("key-{n}")))
        .collect();
    let _: u32 = stopped(restarted);
    for (n, (status, read)) in got.iter().enumerate() {
        assert_eq!(
            status,
            "HTTP/1.1 200 OK",
            "key-{n} with the origin gone: {}",
            String::from_utf8_lossy(read)
        );
        assert!(*read == body(n, BODY), "key-{n}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
