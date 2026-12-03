// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A node learning its cluster from a name whose records are the nodes,
//! as a Kubernetes headless service gives them: a replica added is found
//! at the next resolution, one removed leaves, one that does not answer is
//! left out, and a name that no longer resolves keeps the last map.

use crate::rig::MS;
use longshore_common::io::{BufId, Completion, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::server::{Behavior, Server, ServerConfig};
use longshore_s3::shards::Node;
use longshore_s3_cache::membership::Membership;
use longshore_s3_cache::refresher::{Refresher, RefresherConfig, RefresherSizes, Source};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

const HEARTBEAT: u64 = 1 << 50;
pub const NS: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 53)), 53);
const PORT: u16 = 9000;
const B: [u8; 4] = [10, 1, 0, 2];
const C: [u8; 4] = [10, 1, 0, 3];
const GONE: [u8; 4] = [10, 1, 0, 9];

/// A nameserver that answers every name with the A records it is given,
/// and no AAAA records; or nothing at all.
pub struct Names {
    pub sock: Sock,
    pub buf: BufId,
    pub token: u64,
    pub records: Vec<[u8; 4]>,
    pub answering: bool,
}

impl Names {
    pub fn start(io: &mut SimIo, sock: Sock, buf: BufId, token: u64) -> Names {
        io.bind_udp(sock, NS);
        let names = Names {
            sock,
            buf,
            token,
            records: Vec::new(),
            answering: true,
        };
        names.listen(io);
        names
    }

    fn listen(&self, io: &mut SimIo) {
        let op = Op::Recv {
            sock: self.sock,
            buf: self.buf,
            off: 0,
            len: 512,
        };
        io.submit(Token::new(self.token), op).unwrap();
    }

    /// Take `c` if it is the nameserver's: whether it was.
    pub fn on(&mut self, io: &mut SimIo, c: Completion) -> bool {
        if c.token().get() == self.token + 1 {
            self.listen(io);
            return true;
        }
        if c.token().get() != self.token {
            return false;
        }
        let Ok(n) = usize::try_from(c.result()) else {
            self.listen(io);
            return true;
        };
        if !self.answering {
            self.listen(io);
            return true;
        }
        let m = io.buf(self.buf);
        // A response, recursion available, no error.
        (m[2], m[3]) = (0x81, 0x80);
        let a = m[n - 3] == 1;
        let mut at = n;
        let mut count = 0u8;
        for addr in self.records.iter().filter(|_| a) {
            m[at..at + 12].copy_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4]);
            m[at + 12..at + 16].copy_from_slice(addr);
            (at, count) = (at + 16, count + 1);
        }
        m[7] = count;
        let send = Op::Send {
            sock: self.sock,
            buf: self.buf,
            off: 0,
            len: at as u32,
            zero_copy: false,
        };
        io.submit(Token::new(self.token + 1), send).unwrap();
        true
    }
}

/// A node at `ip` that tells its shards, as `name` with one core, to as
/// many asks as `rounds`.
fn node(io: &mut SimIo, ip: [u8; 4], name: &str, at: (u32, u64), rounds: usize) -> Server {
    let (first, tokens) = at;
    let cfg = ServerConfig::builder(Sock::new(first), 2, first + 1, first + 1, 4096, tokens)
        .head_max(4096)
        .build()
        .unwrap();
    let mut server = Server::new(cfg);
    let addr = SocketAddr::new(IpAddr::from(ip), PORT);
    assert_eq!(server.start(io, addr).unwrap(), addr);
    let body = format!("shards 1 0\nnode {name} - 0 {PORT}\n");
    let answer = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let answer: &'static [u8] = Box::leak(answer.into_bytes().into_boxed_slice());
    for _ in 0..rounds {
        server.script(Behavior::Raw(answer));
    }
    server
}

/// The names of the nodes in the map published last.
fn named_in(membership: &Membership) -> Vec<String> {
    let (_, map) = membership.since(0).expect("a map published");
    let mut named: Vec<String> = map
        .nodes()
        .map(|n| String::from_utf8_lossy(n.name()).into_owned())
        .collect();
    named.sort();
    named
}

#[test]
fn a_name_s_records_are_the_cluster_as_it_scales() {
    let base = Limits::BASE
        .with_sockets_max(7)
        .with_buffers(9)
        .with_buffer_size(4096)
        .with_small_buffer_size(4096)
        .with_ops_max(24);
    let source = Source::Name {
        host: "cache.cluster.test".to_string(),
        port: PORT,
        servers: vec![NS],
    };
    let sizes = RefresherSizes::new(source, 1 << 40).with_times(1_000 * MS, 200 * MS);
    let (limits, cfg) = RefresherConfig::plan(base, sizes).unwrap();
    let mut io = SimIo::new(limits, 1, Faults::NONE);
    let mut b = node(&mut io, B, "b", (0, 3 << 40), 16);
    let mut c = node(&mut io, C, "c", (3, 5 << 40), 16);
    let mut dns = Names::start(&mut io, Sock::new(6), BufId::new(8), 6 << 40);
    dns.records = vec![B, GONE];
    let membership = Arc::new(Membership::new());
    let own = Node::new(b"a", None, &[PORT]).unwrap();
    let mut refresher = Refresher::new(cfg, &limits, own, Arc::clone(&membership)).unwrap();
    refresher.start(&mut io);
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: MS })
        .unwrap();
    let mut out = Completions::new(64);
    let mut run = |sim: &mut SimIo, names: &mut Names, until: u64| {
        while sim.now_ns() < until {
            sim.tick(true, &mut out).unwrap();
            while let Some(done) = out.pop() {
                if done.token().get() == HEARTBEAT {
                    refresher.poll(sim);
                    let tick = Op::Timeout { nanos: 10 * MS };
                    sim.submit(Token::new(HEARTBEAT), tick).unwrap();
                } else if !refresher.on_completion(sim, done) && !names.on(sim, done) {
                    let _: bool = b.on_completion(sim, done) || c.on_completion(sim, done);
                }
            }
        }
    };
    run(&mut io, &mut dns, 2_500 * MS);
    assert_eq!(
        named_in(&membership),
        ["a", "b"],
        "the node that does not answer left out"
    );
    // A replica added.
    dns.records = vec![B, GONE, C];
    run(&mut io, &mut dns, 5_000 * MS);
    assert_eq!(named_in(&membership), ["a", "b", "c"]);
    // One removed.
    dns.records = vec![C];
    run(&mut io, &mut dns, 7_500 * MS);
    assert_eq!(named_in(&membership), ["a", "c"]);
    // The name no longer resolves: the last map stays.
    dns.answering = false;
    run(&mut io, &mut dns, 11_000 * MS);
    assert_eq!(named_in(&membership), ["a", "c"]);
}
