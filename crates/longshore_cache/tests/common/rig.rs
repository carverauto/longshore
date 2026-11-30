// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache and its clients on one simulated backend. Every step is one
//! tick with its completions handed out and the cache polled; the cache's
//! books are checked after each.

use super::peer::{Peer, PEER_TOKENS};
use longshore_cache::{Cache, CacheConfig, CacheSizes, Stopper};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::{Faults, SimIo};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

pub const MS: u64 = 1_000_000;
/// Where the cache listens.
pub const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 9)), 9000);
/// The clients' buffers, and the cache's small ones.
pub const BUF: u32 = 4096;
pub const HEAD: u32 = 1024;
/// The clients' tokens, the cache's, and the rig's own timer.
const PEERS_AT: u64 = 1 << 40;
const CACHE_AT: u64 = 2 << 40;
const HEARTBEAT: u64 = 1 << 50;
const WAKE: u64 = HEARTBEAT + 1;

/// A request with no body, kept alive.
pub const GET: &[u8] = b"GET /bucket/key HTTP/1.1\r\nHost: cache.test\r\n\r\n";
/// The same, asking the cache to close behind its answer.
pub const GET_CLOSE: &[u8] =
    b"GET /bucket/key HTTP/1.1\r\nHost: cache.test\r\nConnection: close\r\n\r\n";

/// The cache's 503, whole.
pub const BUSY: &str = "HTTP/1.1 503 Service Unavailable\r\n\
Content-Type: application/xml\r\n\
Content-Length: 126\r\n\
Retry-After: 1\r\n\
\r\n\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<Error><Code>SlowDown</Code><Message>Please reduce your request rate.</Message></Error>";

/// What a cache planned beside `peers` clients needs of the backend.
pub fn limits(peers: u32, conns: u32) -> (Limits, CacheConfig) {
    let base = Limits::BASE
        .with_sockets_max(peers)
        .with_buffers(2 * peers)
        .with_buffer_size(BUF)
        .with_small_buffer_size(HEAD)
        // A peer has its operation and its close; the rig has its timer
        // and its wait for a wake.
        .with_ops_max(2 * peers + 2);
    let sizes = CacheSizes::new(conns).with_token_base(CACHE_AT);
    CacheConfig::plan(base, sizes).expect("the rig's plan")
}

pub struct Rig {
    pub io: SimIo,
    pub cache: Cache,
    pub peers: Vec<Peer>,
    pub out: Completions,
    /// Completions that were nobody's.
    pub unowned: u32,
    /// Wakes of the backend from another thread.
    pub woken: u32,
    /// The cache's books disagreed after a step.
    pub broken: Option<&'static str>,
}

impl Rig {
    /// A cache of `conns` connections, listening, beside `peers` clients
    /// that have not started.
    pub fn new(io: SimIo, config: CacheConfig, limits: &Limits, peers: u32) -> Rig {
        Rig::build(io, Cache::new(config, limits), peers)
    }

    /// As [`Rig::new`], the cache heeding `stopper`.
    pub fn stoppable(io: SimIo, config: CacheConfig, limits: &Limits, stopper: &Stopper) -> Rig {
        let cache = Cache::new(config, limits).with_stopper(stopper);
        let mut rig = Rig::build(io, cache, limits.buffers() / 2);
        rig.io
            .submit(Token::new(WAKE), Op::AwaitWake)
            .expect("the rig's wait for a wake");
        rig
    }

    fn build(mut io: SimIo, mut cache: Cache, peers: u32) -> Rig {
        assert_eq!(
            cache.listen(&mut io, ADDR).expect("the cache listens"),
            ADDR
        );
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .expect("the rig's timer");
        let peer = |i: u32| {
            let bufs = (BufId::new(2 * i), BufId::new(2 * i + 1));
            Peer::new(Sock::new(i), bufs, PEERS_AT + u64::from(i) * PEER_TOKENS)
        };
        Rig {
            io,
            cache,
            peers: (0..peers).map(peer).collect(),
            out: Completions::new(64),
            unowned: 0,
            woken: 0,
            broken: None,
        }
    }

    /// A rig on a seeded simulator.
    pub fn seeded(seed: u64, faults: Faults, peers: u32, conns: u32) -> Rig {
        let (limits, config) = limits(peers, conns);
        Rig::new(SimIo::new(limits, seed, faults), config, &limits, peers)
    }

    /// A rig whose every decision is asked of `chooser`.
    pub fn chosen(chooser: Chooser, faults: Faults, peers: u32, conns: u32) -> Rig {
        let (limits, config) = limits(peers, conns);
        let io = SimIo::with_chooser(limits, 1, faults, chooser);
        Rig::new(io, config, &limits, peers)
    }

    /// Start client `i`: send `request`, wait for `expect` bytes.
    pub fn start(&mut self, i: usize, request: &[u8], expect: usize) {
        self.peers[i].start(&mut self.io, ADDR, request, expect as u32);
    }

    /// One tick, its completions handed out, the cache polled and its
    /// books checked. `false` when the simulator can go no further.
    pub fn step(&mut self) -> bool {
        if self.io.tick(true, &mut self.out).is_err() {
            return false;
        }
        while let Some(c) = self.out.pop() {
            if c.token().get() == HEARTBEAT {
                self.io
                    .submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                    .expect("the rig's timer");
            } else if c.token().get() == WAKE {
                self.woken += 1;
            } else if !self.cache.on_completion(&mut self.io, c)
                && !self
                    .peers
                    .iter_mut()
                    .any(|p| p.on_completion(&mut self.io, c))
            {
                self.unowned += 1;
            }
        }
        let now = self.io.now_ns();
        self.cache.poll(&mut self.io, now);
        if let Err(broken) = self.cache.audit() {
            self.broken = Some(broken.what());
        }
        true
    }

    /// Whether every client is done and the cache owes nothing.
    pub fn settled(&self) -> bool {
        self.peers.iter().all(Peer::done) && self.cache.at_rest()
    }

    /// Step until settled, or fail after `steps` steps.
    pub fn run(&mut self, steps: u32) {
        for _ in 0..steps {
            if self.settled() {
                return;
            }
            assert!(self.step(), "the simulator can go no further");
            assert_eq!(self.broken, None, "the cache's books disagree");
        }
        panic!("not settled after {steps} steps: {:?}", self.peers);
    }

    /// What client `i` received.
    pub fn received(&mut self, i: usize) -> Vec<u8> {
        self.peers[i].received(&mut self.io).to_vec()
    }
}
