// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A node learning the shards of its cluster: asking each node it lists,
//! leaving out one that does not answer, and publishing the map.

use crate::rig::MS;
use longshore_common::io::{Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::server::{Behavior, Server, ServerConfig};
use longshore_s3::shards::Node;
use longshore_s3_cache::membership::Membership;
use longshore_s3_cache::refresher::{Refresher, RefresherConfig, RefresherSizes, Source};
use std::net::SocketAddr;
use std::sync::Arc;

const HEARTBEAT: u64 = 1 << 50;

/// A node `b`'s answer to a request for its shards.
fn b_answer() -> &'static [u8] {
    let body = "shards 1 0\nnode b - 0 9100,9101\n";
    let answer = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    Box::leak(answer.into_bytes().into_boxed_slice())
}

#[test]
fn a_round_learns_the_nodes_that_answer_and_leaves_out_one_that_does_not() {
    let b_addr: SocketAddr = "192.0.2.10:9000".parse().unwrap();
    let gone: SocketAddr = "192.0.2.11:9000".parse().unwrap();
    let base = Limits::BASE
        .with_sockets_max(3)
        .with_buffers(4)
        .with_buffer_size(4096)
        .with_small_buffer_size(4096)
        .with_ops_max(8);
    let sizes = RefresherSizes::new(Source::Nodes(vec![b_addr, gone]), 1 << 40)
        .with_times(1_000 * MS, 200 * MS);
    let (limits, cfg) = RefresherConfig::plan(base, sizes).unwrap();
    let mut io = SimIo::new(limits, 1, Faults::NONE);
    let server_cfg = ServerConfig::builder(Sock::new(0), 2, 1, 0, 4096, 3 << 40)
        .head_max(4096)
        .build()
        .unwrap();
    let mut server = Server::new(server_cfg);
    assert_eq!(server.start(&mut io, b_addr).unwrap(), b_addr);
    server.script(Behavior::Raw(b_answer()));
    let membership = Arc::new(Membership::new());
    let own = Node::new(b"a", None, &[9000, 9001]).unwrap();
    let mut refresher = Refresher::new(cfg, &limits, own, Arc::clone(&membership)).unwrap();
    refresher.start(&mut io);
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: MS })
        .unwrap();
    let mut out = Completions::new(64);
    while io.now_ns() < 500 * MS {
        io.tick(true, &mut out).unwrap();
        while let Some(c) = out.pop() {
            if c.token().get() == HEARTBEAT {
                refresher.poll(&mut io);
                io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                    .unwrap();
                continue;
            }
            if !refresher.on_completion(&mut io, c) {
                let _: bool = server.on_completion(&mut io, c);
            }
        }
    }
    let (_, map) = membership.since(0).expect("a map published");
    let names: Vec<&[u8]> = map.nodes().map(Node::name).collect();
    assert_eq!(names, [&b"a"[..], b"b"], "`gone` left out");
    let b = map.nodes().find(|n| n.name() == b"b").unwrap();
    assert_eq!(
        (b.addr(), b.ports()),
        (Some(b_addr.ip()), &[9100, 9101][..])
    );
    assert_eq!(
        map.node(0).unwrap().addr(),
        None,
        "the node itself, as it says it is"
    );
}

#[test]
fn a_shard_tells_its_node_and_the_map_it_holds() {
    use crate::front::{Front, Plan};
    use crate::writes::ask;
    let mut f = Front::new(Plan::new(3, 8));
    let ip = "10.1.0.5".parse().unwrap();
    let own = Node::new(b"cache-0", None, &[9000, 9001]).unwrap();
    let membership = Arc::new(Membership::new());
    let other = Node::new(b"cache-1", Some(ip), &[9000]).unwrap();
    let map = longshore_s3::shards::Shards::new()
        .with(own)
        .and_then(|m| m.with(other))
        .unwrap();
    assert!(membership.publish(&map));
    f.cache.join(own, 1, Arc::clone(&membership));
    let shards = b"GET /?x-longshore-shards HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    let (head, doc) = ask(&mut f, 0, shards);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    let told = longshore_s3::shards::Shards::read(&doc, Some(ip)).unwrap();
    assert_eq!(
        told.nodes().map(Node::name).collect::<Vec<_>>(),
        [&b"cache-0"[..]]
    );
    let all = b"GET /?x-longshore-membership HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    let (whole, map_doc) = ask(&mut f, 1, all);
    assert!(whole.starts_with("HTTP/1.1 200 OK\r\n"), "{whole}");
    assert_eq!(
        longshore_s3::shards::Shards::read(&map_doc, None),
        Some(map)
    );
    // A map published later is the one told after the next poll.
    let more = map
        .with(Node::new(b"cache-2", Some(ip), &[9000]).unwrap())
        .unwrap();
    assert!(membership.publish(&more));
    let (_, later) = ask(&mut f, 2, all);
    assert_eq!(longshore_s3::shards::Shards::read(&later, None), Some(more));
    assert_eq!(f.cache.counts().shards_told(), 3);
    assert!(f.let_go(&[]), "every chunk free");
}

#[test]
fn a_shard_tells_its_node_as_leaving_once_its_map_says_so() {
    use crate::front::{Front, Plan};
    use crate::writes::ask;
    let mut f = Front::new(Plan::new(2, 8));
    let own = Node::new(b"cache-0", None, &[9000]).unwrap();
    let membership = Arc::new(Membership::new());
    assert!(membership.publish(&longshore_s3::shards::Shards::new().with(own).unwrap()));
    f.cache.join(own, 0, Arc::clone(&membership));
    let shards = b"GET /?x-longshore-shards HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    let (_, before) = ask(&mut f, 0, shards);
    let told = longshore_s3::shards::Shards::read(&before, None).unwrap();
    assert!(!told.nodes().next().unwrap().is_leaving());
    let leaving = longshore_s3::shards::Shards::new()
        .with(own.leaving(true))
        .unwrap();
    assert!(membership.publish(&leaving));
    let (_, after) = ask(&mut f, 1, shards);
    let later = longshore_s3::shards::Shards::read(&after, None).unwrap();
    assert!(
        later.nodes().next().unwrap().is_leaving(),
        "told as the map has it"
    );
}
