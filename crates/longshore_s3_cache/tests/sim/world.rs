// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A simulated cluster: nodes of one shard each, which find each other by
//! a name a nameserver resolves, one origin, a client that routes by the
//! map and plain clients that send anywhere, all on one backend. Nodes are
//! added and removed by the name's records, and a client is cut off from a
//! node and joined to it again.

use crate::named::{Names, NS};
use crate::peer::{Peer, PEER_TOKENS};
use crate::rig::{client as http_setup, origin, MS};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::client::ClientConfig;
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3::client::{Buffer, Client, Layout, Output, Pending, Route, Worker, NOTICES};
use longshore_s3::creds::Credentials;
use longshore_s3::membership::Membership;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use longshore_s3::shards::{Node, Shards};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::refresher::{Refresher, RefresherConfig, RefresherSizes, Source};
use longshore_s3_cache::store::{StoreSizes, BLOCK_MIN};
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes, Event, Origin};
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::ops::Range;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

/// Nodes planned, and those started at first.
pub const NODES: usize = 4;
pub const STARTED: usize = 3;
/// The plain clients.
const PEERS: u32 = 4;
/// Connections of the origin, of each cache, and of the routing client.
const ORIGIN_CONNS: u32 = 8;
const CONNS: u32 = 16;
const CLIENT_CONNS: u32 = 3;
const LARGE: u32 = 4 * BLOCK_MIN;
const SMALL: u32 = 16 * 1024;
const OPS: u32 = 4;
pub const BODY: usize = 3 * BLOCK_MIN as usize + 100;
const ORIGIN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);
const HEARTBEAT: u64 = 1 << 50;
/// How long a read waits for its shard.
pub const DEADLINE: u64 = 500 * MS;

/// Node `k`'s address.
pub fn ip(k: usize) -> [u8; 4] {
    [10, 0, 0, 1 + k as u8]
}

/// Its own port, and the port the nodes share.
pub fn own(k: usize) -> SocketAddr {
    SocketAddr::from((ip(k), 9100))
}
pub fn shared(k: usize) -> SocketAddr {
    SocketAddr::from((ip(k), 9000))
}

/// One node: its cache, and the refresher that learns the cluster for it.
pub struct NodeRig {
    pub cache: Cache,
    pub refresher: Refresher,
    /// Its sockets: its cache's and its refresher's.
    pub socks: Range<u32>,
    /// Serving: listening, its refresher polled.
    pub up: bool,
}

pub struct World {
    pub io: SimIo,
    pub origin: Server,
    pub names: Names,
    pub nodes: Vec<NodeRig>,
    pub peers: Vec<Peer>,
    pub worker: Worker,
    pub client: Client,
    /// The map the routing client routes by.
    pub client_map: Arc<Membership>,
    /// The routing client's sockets.
    pub client_socks: Range<u32>,
    pub out: Completions,
}

/// Each node's cache counts as planned.
fn sizes(k: usize) -> CacheSizes {
    let store = StoreSizes::new(64, 64).with_block(BLOCK_MIN);
    CacheSizes::new(CONNS, store)
        .with_token_base((10 + k as u64) << 40)
        .with_fills(FillSizes::new(4, 64).with_room(32))
        .with_origins(1, 2, 8)
        .with_shards(true)
}

fn credentials() -> Credentials {
    Credentials::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY").unwrap()
}

impl World {
    /// A cluster of [`NODES`] planned, [`STARTED`] of them serving and in
    /// the name's records, on `seed`'s network with `faults`.
    pub fn new(seed: u64, faults: Faults) -> World {
        // Large buffers first, and the routing client's heads: whatever
        // plans small buffers after them keeps its places.
        let peer_socks = PEERS;
        let origin_sock = peer_socks;
        let dns_sock = origin_sock + 1 + ORIGIN_CONNS;
        let client_first = dns_sock + 1;
        let base = Limits::BASE
            .with_sockets_max(client_first + 2 * CLIENT_CONNS)
            .with_buffers(2 * PEERS + 2 * ORIGIN_CONNS + 1 + 2)
            .with_buffer_size(LARGE)
            .with_small_buffers(2 * CLIENT_CONNS)
            .with_small_buffer_size(SMALL)
            .with_ops_max(2 * PEERS + ORIGIN_CONNS + 4 + 3 * 2 * CLIENT_CONNS + 16);
        let (limits, planned) = plan_nodes(base);
        let mut io = SimIo::new(limits, seed, faults);
        let origin_cfg = ServerConfig::builder(
            Sock::new(origin_sock),
            ORIGIN_CONNS,
            origin_sock + 1,
            2 * PEERS,
            LARGE,
            3 << 40,
        )
        .head_max(SMALL)
        .objects_max(64)
        .build()
        .unwrap();
        let mut origin_server = Server::new(origin_cfg);
        assert_eq!(origin_server.start(&mut io, ORIGIN).unwrap(), ORIGIN);
        let dns_buf = BufId::new(2 * PEERS + 2 * ORIGIN_CONNS);
        let mut names = Names::start(&mut io, Sock::new(dns_sock), dns_buf, 33 << 40);
        names.records = (0..STARTED).map(ip).collect();
        let nodes = planned
            .into_iter()
            .enumerate()
            .map(|(k, planned)| build_node(&mut io, &limits, k, planned))
            .collect();
        let lent = BufId::new(2 * PEERS + 2 * ORIGIN_CONNS + 1);
        let client_map = Arc::new(Membership::new());
        let (worker, client) = routing_client(
            &mut io,
            &limits,
            (client_first, lent),
            Arc::clone(&client_map),
        );
        let peers = (0..PEERS)
            .map(|i| {
                let bufs = (BufId::new(2 * i), BufId::new(2 * i + 1));
                Peer::new(Sock::new(i), bufs, (1 << 40) + u64::from(i) * PEER_TOKENS)
            })
            .collect();
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .unwrap();
        let mut world = World {
            io,
            origin: origin_server,
            names,
            nodes,
            peers,
            worker,
            client,
            client_map,
            client_socks: client_first..client_first + 2 * CLIENT_CONNS,
            out: Completions::new(128),
        };
        for k in 0..STARTED {
            world.start_node(k);
        }
        world
    }

    /// Start node `k`: it listens, and learns the cluster. Its address is
    /// added to the name's records by the caller.
    pub fn start_node(&mut self, k: usize) {
        let n = &mut self.nodes[k];
        assert_eq!(n.cache.listen(&mut self.io, own(k)).unwrap(), own(k));
        assert_eq!(
            n.cache.listen_shared(&mut self.io, shared(k)).unwrap(),
            shared(k)
        );
        n.refresher.start(&mut self.io);
        n.up = true;
    }

    /// Stop node `k`: it stops serving and learning.
    pub fn stop_node(&mut self, k: usize) {
        self.nodes[k].cache.stop(&mut self.io);
        self.nodes[k].up = false;
    }

    /// One tick, its completions handed out, every node and the client
    /// polled.
    pub fn step(&mut self) {
        self.worker.turn(&mut self.io);
        self.io
            .tick(true, &mut self.out)
            .expect("simulation deadlock");
        while let Some(c) = self.out.pop() {
            if c.token().get() == HEARTBEAT {
                for n in self.nodes.iter_mut().filter(|n| n.up) {
                    n.refresher.poll(&mut self.io);
                }
                self.io
                    .submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                    .unwrap();
                continue;
            }
            let io = &mut self.io;
            let taken = self
                .nodes
                .iter_mut()
                .any(|n| n.cache.on_completion(io, c) || n.refresher.on_completion(io, c))
                || self.worker.on_completion(io, c)
                || self.names.on(io, c)
                || self.peers.iter_mut().any(|p| p.on_completion(io, c))
                || self.origin.on_completion(io, c);
            assert!(taken, "a completion nobody's: {c:?}");
        }
        let now = self.io.now_ns();
        for n in &mut self.nodes {
            n.cache.poll(&mut self.io, now);
            while let Some(event) = n.cache.next_event() {
                assert!(matches!(event, Event::Stopped | Event::Store(_)));
            }
            if let Err(broken) = n.cache.audit() {
                panic!("a node's books disagree: {}", broken.what());
            }
        }
        self.worker.turn(&mut self.io);
    }

    /// Step until `ns` more of the backend's time have passed.
    pub fn wait(&mut self, ns: u64) {
        let until = self.io.now_ns() + ns;
        while self.io.now_ns() < until {
            self.step();
        }
    }

    /// Drive until `pending` ends.
    pub fn run<T: Output>(&mut self, pending: Pending<T>) -> T {
        let mut pending = pin!(pending);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..200_000 {
            if let Poll::Ready(v) = pending.as_mut().poll(&mut cx) {
                return v;
            }
            self.step();
        }
        panic!("the operation did not end");
    }

    pub fn buffer(&mut self) -> Buffer {
        let client = self.client.clone();
        let mut taking = pin!(client.buffer());
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..200_000 {
            if let Poll::Ready(b) = taking.as_mut().poll(&mut cx) {
                return b;
            }
            self.step();
        }
        panic!("no buffer came back");
    }

    /// The routing client fetches `key`: its body.
    pub fn fetch(&mut self, key: &str) -> Vec<u8> {
        let into = self.buffer();
        let (got, into) = self.run(self.client.fetch(key, into));
        let len = got.expect("fetched").expect("found");
        into.as_slice()[..len].to_vec()
    }

    /// The routing client stores `body` at `key`.
    pub fn store(&mut self, key: &str, body: &[u8]) {
        let mut b = self.buffer();
        b.as_mut_slice()[..body.len()].copy_from_slice(body);
        let (stored, _) = self.run(self.client.store(key, b, body.len()));
        stored.expect("stored");
    }

    /// The names of the nodes in node `k`'s map.
    pub fn map_of(&self, k: usize) -> Vec<String> {
        let map = self.nodes[k].cache.shards().copied().unwrap_or_default();
        let mut names: Vec<String> = map
            .nodes()
            .map(|n| String::from_utf8_lossy(n.name()).into_owned())
            .collect();
        names.sort();
        names
    }

    /// The node that owns `key` by node 0's map.
    pub fn owner(&self, key: &str) -> usize {
        let map: Shards = self.nodes[0].cache.shards().copied().unwrap_or_default();
        let owner = map.owner(b"bucket", key.as_bytes()).expect("an owner");
        let name = map.node(owner.node).unwrap().name();
        (0..NODES)
            .find(|k| format!("node-{k}").as_bytes() == name)
            .expect("a node of the world")
    }

    /// Share node 0's map with the routing client, as its learner would
    /// have learned it from node 0.
    pub fn client_learns(&mut self) {
        let held = self.nodes[0].cache.shards().copied().unwrap_or_default();
        // A node tells its own address as `-`: the one it was asked at.
        let map = held.nodes().fold(Shards::new(), |m, n| {
            let n = if n.addr().is_none() {
                n.at(IpAddr::from(ip(0)))
            } else {
                *n
            };
            m.with(n).unwrap_or(m)
        });
        let _: bool = self.client_map.publish(&map);
        // The lane takes it at its next heartbeat.
        self.wait(20 * MS);
    }
}

/// A node as planned: its cache's configuration, its refresher's, and its
/// sockets.
type Planned = (CacheConfig, RefresherConfig, Range<u32>);

/// Plan every node's cache and refresher over `base`, one after another.
fn plan_nodes(base: Limits) -> (Limits, Vec<Planned>) {
    let mut limits = base;
    let mut planned = Vec::new();
    for k in 0..NODES {
        let (with_cache, config) = CacheConfig::plan(limits, sizes(k)).expect("a node's plan");
        let source = Source::Name {
            host: "cache.cluster.test".to_string(),
            port: 9000,
            servers: vec![NS],
        };
        let refresh =
            RefresherSizes::new(source, (20 + k as u64) << 40).with_times(200 * MS, 100 * MS);
        let (with_refresher, rcfg) =
            RefresherConfig::plan(with_cache, refresh).expect("a refresher's plan");
        planned.push((
            config,
            rcfg,
            limits.sockets_max()..with_refresher.sockets_max(),
        ));
        limits = with_refresher;
    }
    (limits, planned)
}

/// Node `k` built as planned: not yet serving.
fn build_node(
    io: &mut SimIo,
    limits: &Limits,
    k: usize,
    (config, rcfg, socks): Planned,
) -> NodeRig {
    let mut s3 = origin((limits, &config), 0, http_setup, ORIGIN);
    s3.start(io);
    let mut cache = Cache::new(config, limits, vec![Origin::new("bucket", s3)])
        .unwrap()
        .trusting();
    let name = format!("node-{k}");
    let me = Node::new(name.as_bytes(), None, &[own(k).port()]).unwrap();
    let membership = Arc::new(Membership::new());
    cache.join(me, 0, Arc::clone(&membership));
    let refresher = Refresher::new(rcfg, limits, me, membership).unwrap();
    NodeRig {
        cache,
        refresher,
        socks,
        up: false,
    }
}

/// The routing client: one lane whose origin store and cache store have
/// sockets from `first`, its lent buffers from `lent`, routing by `map`.
fn routing_client(
    io: &mut SimIo,
    limits: &Limits,
    (first, lent): (u32, BufId),
    map: Arc<Membership>,
) -> (Worker, Client) {
    let http = |sock: u32, head: u32, tokens: u64| {
        ClientConfig::builder(CLIENT_CONNS, sock, limits.small(head).get(), LARGE, tokens)
            .head_max(SMALL)
            .request_timeout_ns(2_000 * MS)
            .build()
            .unwrap()
    };
    let origin_store = Config::new(
        Vendor::S3,
        "bucket.objects.test".into(),
        "us-test-1".into(),
        credentials(),
        http(first, 0, 30 << 40),
        Endpoint::Fixed(ORIGIN),
    )
    .with_port(ORIGIN.port())
    .with_requests_max(OPS)
    .with_attempts_max(3)
    .with_backoff_ns(20 * MS)
    .with_backoff_max_ns(100 * MS);
    let cache_store = Config::new(
        Vendor::S3,
        "cache".into(),
        "us-test-1".into(),
        credentials(),
        http(first + CLIENT_CONNS, CLIENT_CONNS, 31 << 40),
        Endpoint::Fixed(own(0)),
    )
    .with_bucket_in_path(Some("bucket".to_string()))
    .with_port(own(0).port())
    .with_requests_max(OPS + NOTICES)
    .with_attempts_max(1);
    let route = Route::new(S3::new(cache_store), map, "bucket", DEADLINE);
    let layout = Layout::new(OPS, lent, 2, 32 << 40, 10 * MS);
    let (worker, lane) = Worker::new(io, S3::new(origin_store), layout).unwrap();
    let mut worker = worker.with_route(route);
    worker.start(io);
    // The simulator lives in the world beside the client.
    (worker, unsafe { Client::over(vec![lane]) })
}
