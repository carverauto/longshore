// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Two nodes of a cluster explored: a client asks node A for a key node B
//! owns, and each node's map may change at any point between two ticks,
//! A's to own the key itself and B's to have A own it: for a while each
//! may think the other owns it. Under every order of completions and of
//! those changes, within a budget of faults: the client receives the
//! object whole or a 503 whole, or a part of one if a fault broke its
//! connection; the request is relayed at most once; the books of both
//! nodes agree after every completion and every poll; and at the end
//! nothing is open, in flight or held on either node.

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::peer::{At, End, Peer};
use crate::rig::{client, origin, MS};
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3::shards::{Node, Shards};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::membership::Membership;
use longshore_s3_cache::store::{StoreSizes, BLOCK_MIN};
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes, Origin};
use longshore_sim::choose::{Asked, Chooser, Fault, Kind, LongshoreFaults};
use longshore_sim::{Faults, SimIo};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

pub const ONCE: &str =
    "the request ends once, with the object or a 503 whole, or a part of one if a fault broke it";
pub const ONE_HOP: &str = "a request is relayed at most once, whatever the two maps say";
pub const BOOKS: &str = "both nodes' books agree after every completion and every poll";
pub const OWNED: &str = "every completion has an owner";
pub const MOVING: &str = "the simulator is never stuck before the end";
pub const REST: &str = "at the end nothing is open, in flight or held on either node";
const INVARIANTS: [&str; 6] = [ONCE, ONE_HOP, BOOKS, OWNED, MOVING, REST];

const CASES: [&str; 3] = [
    "the request relayed to the owner",
    "the request relayed while the maps disagree",
    "a connection reset",
];

const ORIGIN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);
const SMALL: u32 = 4096;
const CONNS: u32 = 3;
const PEERS_AT: u64 = 1 << 40;
const SERVER_AT: u64 = 3 << 40;
const HEARTBEAT: u64 = 1 << 50;
const BODY: &[u8] = b"an object a node of the cluster owns, read through the other";

/// Node `k`'s own port.
fn at(k: u8) -> SocketAddr {
    SocketAddr::from(([10, 0, 0, 1 + k], 9100))
}

/// The address the map names node `k` by: another address of its
/// listener, so that the simulator counts the relays that reach it (an
/// explored build has no counters).
fn alias(k: u8) -> SocketAddr {
    SocketAddr::from(([10, 0, 1, 1 + k], 9100))
}

fn node(k: u8) -> Node {
    Node::new(&[b'a' + k], Some(alias(k).ip()), &[alias(k).port()]).expect("a node")
}

/// The first key `k-<n>` that `owner` owns in `map`.
fn owned_by(map: &Shards, owner: &[u8]) -> String {
    (0..1_000)
        .map(|n| format!("k-{n}"))
        .find(|key| {
            let o = map.owner(b"bucket", key.as_bytes()).expect("an owner");
            map.node(o.node).expect("a node").name() == owner
        })
        .expect("a key it owns")
}

/// What the driver does between two ticks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    /// The client asks node A.
    Start,
    /// A's map changes: A alone, owning every key.
    ChangeA,
    /// B's map changes: B leaving, A owning every key.
    ChangeB,
}
const ACTS: [Act; 3] = [Act::Start, Act::ChangeA, Act::ChangeB];

#[derive(Clone, Copy)]
pub struct Cluster {
    bounds: Bounds,
    faults: Faults,
    cases: &'static [&'static str],
}

impl Cluster {
    pub fn new(bounds: Bounds) -> Cluster {
        Cluster {
            bounds,
            faults: Faults::NONE,
            cases: &[],
        }
    }

    pub fn faults(mut self, faults: Faults) -> Cluster {
        self.faults = faults;
        self
    }

    /// Require the cases without faults.
    pub fn relayed_cases(mut self) -> Cluster {
        self.cases = &CASES[..2];
        self
    }
}

pub struct World {
    io: SimIo,
    nodes: [Cache; 2],
    maps: [Arc<Membership>; 2],
    server: Server,
    peer: Peer,
    out: Completions,
    key: String,
    /// The acts done, a bit each.
    done: u8,
    unowned: u32,
    broken: Option<&'static str>,
    stuck: bool,
    /// A fault that breaks a connection fired.
    broke: bool,
    /// Something was left at the end.
    left: bool,
    cases: u8,
}

impl World {
    fn new(chooser: Chooser, faults: Faults) -> World {
        let base = Limits::BASE
            .with_sockets_max(1 + 1 + CONNS)
            .with_buffers(2 * CONNS)
            .with_buffer_size(4096)
            .with_small_buffers(2)
            .with_small_buffer_size(SMALL)
            .with_ops_max(2 + CONNS + 1 + 1);
        let sizes = |k: u64| {
            CacheSizes::new(
                CONNS,
                StoreSizes::new(4, 4).with_block(BLOCK_MIN).with_key_max(16),
            )
            .with_token_base((10 + k) << 40)
            .with_fills(FillSizes::new(1, 8))
            .with_origins(1, 1, 2)
            .with_shards(true)
        };
        let (with_a, cfg_a) = CacheConfig::plan(base, sizes(0)).expect("a's plan");
        let (limits, cfg_b) = CacheConfig::plan(with_a, sizes(1)).expect("b's plan");
        let mut io = SimIo::with_chooser(limits, 1, faults, chooser);
        let server_cfg = ServerConfig::builder(Sock::new(1), CONNS, 2, 0, 4096, SERVER_AT)
            .head_max(SMALL)
            .objects_max(2)
            .build()
            .expect("the origin's configuration");
        let mut server = Server::new(server_cfg);
        assert_eq!(server.start(&mut io, ORIGIN).expect("the origin"), ORIGIN);
        let both = Shards::new()
            .with(node(0))
            .and_then(|m| m.with(node(1)))
            .expect("a map");
        let key = owned_by(&both, b"b");
        let _: Option<&[u8]> = server.store_object(&format!("/{key}"), BODY);
        let build = |sim: &mut SimIo, cfg: CacheConfig, k: u8| {
            let mut s3 = origin((&limits, &cfg), 0, client, ORIGIN);
            s3.start(sim);
            let mut cache = Cache::new(cfg, &limits, vec![Origin::new("bucket", s3)])
                .expect("a node")
                .trusting();
            let map = Arc::new(Membership::new());
            assert!(map.publish(&both));
            cache.join(node(k), 0, Arc::clone(&map));
            assert_eq!(cache.listen(sim, at(k)).expect("listening"), at(k));
            sim.route(alias(k), at(k), 0);
            (cache, map)
        };
        let (a, map_a) = build(&mut io, cfg_a, 0);
        let (b, map_b) = build(&mut io, cfg_b, 1);
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .expect("the timer");
        let peer = Peer::new(Sock::new(0), (limits.small(0), limits.small(1)), PEERS_AT);
        World {
            io,
            nodes: [a, b],
            maps: [map_a, map_b],
            server,
            peer,
            out: Completions::new(64),
            key,
            done: 0,
            unowned: 0,
            broken: None,
            stuck: false,
            broke: false,
            left: false,
            cases: 0,
        }
    }

    fn request(&self) -> Vec<u8> {
        format!(
            "GET /bucket/{} HTTP/1.1\r\nHost: cache.test\r\nConnection: close\r\n\r\n",
            self.key
        )
        .into_bytes()
    }

    fn act(&mut self, act: Act) {
        match act {
            Act::Start => {
                let request = self.request();
                self.peer.start(&mut self.io, at(0), &request, 1 << 20);
            }
            Act::ChangeA => {
                let alone = Shards::new().with(node(0)).expect("a map");
                let _: bool = self.maps[0].publish(&alone);
            }
            Act::ChangeB => {
                let leaving = Shards::new()
                    .with(node(0))
                    .and_then(|m| m.with(node(1).leaving(true)))
                    .expect("a map");
                let _: bool = self.maps[1].publish(&leaving);
            }
        }
    }

    /// One tick, its completions handed out, both nodes polled and their
    /// books checked after each. `false` when the simulator is stuck.
    fn tick(&mut self) -> bool {
        if self.io.tick(true, &mut self.out).is_err() {
            self.stuck = true;
            return false;
        }
        while let Some(c) = self.out.pop() {
            if c.token().get() == HEARTBEAT {
                let beat = Op::Timeout { nanos: 10 * MS };
                self.stuck |= self.io.submit(Token::new(HEARTBEAT), beat).is_err();
            } else {
                let io = &mut self.io;
                let taken = self.nodes.iter_mut().any(|n| n.on_completion(io, c))
                    || self.peer.on_completion(io, c)
                    || self.server.on_completion(io, c);
                self.unowned += u32::from(!taken);
            }
            self.check();
        }
        let now = self.io.now_ns();
        for n in &mut self.nodes {
            n.poll(&mut self.io, now);
        }
        self.check();
        true
    }

    fn check(&mut self) {
        for n in &self.nodes {
            if let Err(broken) = n.audit() {
                self.broken = self.broken.or(Some(broken.what()));
            }
        }
    }

    /// Relays that reached a node: connects through the map's addresses.
    fn hops(&self) -> u64 {
        self.io.route_connects(alias(0)) + self.io.route_connects(alias(1))
    }

    fn quiet(&self) -> bool {
        (self.peer.at == At::Idle || self.peer.done())
            && self
                .nodes
                .iter()
                .all(|n| n.at_rest() && n.open() == 0 && n.fills().at_rest())
    }

    fn settled(&self) -> bool {
        self.done.count_ones() as usize == ACTS.len() && self.quiet()
    }

    /// Whether the client has read what it should have.
    fn read_well(&self) -> bool {
        let got = &self.io.peek(self.peer.rx)[..self.peer.have as usize];
        let head_end = got.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4);
        let fine = match head_end {
            None => b"HTTP/1.1 ".starts_with(got) || got.starts_with(b"HTTP/1.1 "),
            Some(end) => {
                let head = &got[..end];
                if head.starts_with(b"HTTP/1.1 200 OK\r\n") {
                    BODY.starts_with(&got[end..])
                } else {
                    head.starts_with(b"HTTP/1.1 503 ")
                }
            }
        };
        let whole = match head_end {
            Some(end) if got.starts_with(b"HTTP/1.1 200 OK\r\n") => &got[end..] == BODY,
            Some(_) => true,
            None => false,
        };
        match self.peer.end {
            None | Some(End::Whole) => fine,
            Some(End::Finished) => fine && (whole || self.broke),
            Some(End::Failed(_)) => fine && self.broke,
        }
    }

    fn leftover(&mut self) -> bool {
        // Nothing held but by the store, once it forgets the key.
        let key = self.key.clone();
        self.nodes.iter_mut().any(|n| {
            let (store, x) = n.store_mut();
            let _: bool = store.forget(x, longshore_s3_cache::store::Path::new(0, key.as_bytes()));
            let memory = store.config().memory() as usize;
            n.extents().free_count() != memory
        })
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Cluster {}

impl Scenario for Cluster {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        World::new(chooser, self.faults)
    }

    fn chooser<'r>(&self, run: &'r World) -> &'r Chooser {
        run.io.chooser()
    }

    fn chooser_mut<'r>(&self, run: &'r mut World) -> &'r mut Chooser {
        run.io.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &World, _: &World) -> Option<bool> {
        None
    }

    fn step(&self, run: &mut World) -> Stepped {
        run.cases = 0;
        let open: Vec<usize> = (0..ACTS.len())
            .filter(|k| run.done & (1 << k) == 0)
            .collect();
        let quiet = run.quiet();
        let chooser = run.io.chooser_mut();
        let chosen = match (open.len(), quiet) {
            (0, _) => None,
            (n, true) => Some(chooser.below(Kind::Act, n as u64) as usize),
            (n, false) => (chooser.below(Kind::Act, n as u64 + 1) as usize).checked_sub(1),
        };
        let before = run.hops();
        if let Some(c) = chosen {
            let k = open[c];
            run.done |= 1 << k;
            run.act(ACTS[k]);
        } else if !run.tick() {
            return Stepped::Ended;
        }
        run.broke |= run.io.chooser().script().is_some_and(|s| {
            s.asked().iter().zip(s.given()).any(|(d, &g)| {
                g == 1
                    && matches!(
                        d.asked(),
                        Asked::Fault(Fault::RESET | Fault::CONNECT_REFUSED)
                    )
            })
        });
        if run.hops() > before {
            let disagree = run.done & 0b110 != 0 && run.done & 0b110 != 0b110;
            run.cases |= 1 | u8::from(disagree) << 1;
        }
        run.cases |= u8::from(run.broke) << 2;
        if run.settled() {
            run.left = run.leftover();
            Stepped::Ended
        } else {
            Stepped::Going
        }
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, run: &World, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        let mut dead: Vec<BufId> = run.nodes.iter().flat_map(|n| n.dead_buffers()).collect();
        dead.extend(run.server.dead_buffers());
        dead.extend(run.peer.dead_buffer());
        run.io.digest_except(&dead, d);
        for n in &run.nodes {
            n.digest(d);
            for (buf, from, to) in n.live_spans() {
                d.add(&(buf, from, to));
                d.add_contents(&run.io.peek(buf)[from as usize..to as usize]);
            }
        }
        run.server.digest(d);
        run.out.digest(d);
        d.add(&run.peer);
        d.add(&(
            run.done,
            run.unowned,
            run.broken,
            run.stuck,
            run.broke,
            run.left,
        ));
        into.add(&d.digest());
    }

    fn seen(&self, run: &World) -> Seen {
        let mut seen = Seen::new().settled(run.settled());
        let mut probe = |i: usize, broken: bool| {
            if broken {
                seen = seen.broken(i);
            }
        };
        probe(0, !run.read_well());
        probe(1, run.hops() > 1);
        probe(2, run.broken.is_some());
        probe(3, run.unowned != 0);
        probe(4, run.stuck);
        probe(5, run.left);
        for (local, name) in self.cases.iter().enumerate() {
            let case = CASES.iter().position(|c| c == name).expect("a case");
            if run.cases & (1 << case) != 0 {
                seen = seen.reached(local);
            }
        }
        seen
    }

    fn invariants(&self) -> &'static [&'static str] {
        &INVARIANTS
    }

    fn cases(&self) -> &'static [&'static str] {
        self.cases
    }

    fn bounds(&self) -> Bounds {
        self.bounds
    }
}
