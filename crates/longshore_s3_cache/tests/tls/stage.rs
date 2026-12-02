// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache in front of an origin, as `tests/common/front.rs` builds one,
//! serving TLS or in the clear, with clients of either kind: the same
//! requests are run through both and what the clients received set side
//! by side. Every step is one tick with its completions handed out and
//! the cache polled; the cache's books are checked after every completion
//! and every poll.
//!
//! Each client has four large buffers, plaintext and TLS, whichever kind
//! it is; the origin's follow; the cache's TLS buffers come last.

use super::client::{self, TlsPeer, NAME};
use super::front::{Plan, CONNS, LARGE, RELAYS, SMALL};
use super::peer::{End, Peer, PEER_TOKENS};
use super::rig::{client, origin, ADDR, MS, ORIGIN_ADDR};
use longshore_common::io::{BufId, Completion, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::SimIo;
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3_cache::store::Path;
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes, Origin, ServerSetup};
use longshore_tls::handshake::ClientSetup;

const PEERS_AT: u64 = 1 << 40;
const CACHE_AT: u64 = 2 << 40;
const SERVER_AT: u64 = 3 << 40;
const HEARTBEAT: u64 = 1 << 50;

/// A certificate for [`NAME`] and its key, both DER.
pub struct Identity {
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
}

/// A new self-signed identity for [`NAME`].
pub fn identity() -> Identity {
    let made = rcgen::generate_simple_self_signed(vec![NAME.to_string()]).expect("a certificate");
    Identity {
        cert: made.cert.der().to_vec(),
        key: made.signing_key.serialize_der(),
    }
}

/// A client of either kind.
pub enum Client {
    Plain(Peer),
    Tls(Box<TlsPeer>),
}

impl Client {
    fn on_completion(&mut self, io: &mut SimIo, c: Completion) -> bool {
        match self {
            Client::Plain(p) => p.on_completion(io, c),
            Client::Tls(p) => p.on_completion(io, c),
        }
    }

    pub fn done(&self) -> bool {
        match self {
            Client::Plain(p) => p.done(),
            Client::Tls(p) => p.done(),
        }
    }

    fn idle(&self) -> bool {
        match self {
            Client::Plain(p) => p.at == super::peer::At::Idle,
            Client::Tls(p) => p.at == client::At::Idle,
        }
    }

    pub fn stalled(&self) -> bool {
        match self {
            Client::Plain(p) => p.at == super::peer::At::Stalled,
            Client::Tls(p) => p.at == client::At::Stalled,
        }
    }

    pub fn end(&self) -> Option<End> {
        match self {
            Client::Plain(p) => p.end,
            Client::Tls(p) => p.end,
        }
    }
}

pub struct Stage {
    pub io: SimIo,
    pub cache: Cache,
    pub server: Server,
    pub clients: Vec<Client>,
    pub out: Completions,
    /// The cache's certificate.
    pub id: Identity,
    pub tls: bool,
    /// Completions that were nobody's.
    pub unowned: u32,
    /// The first disagreement of the cache's books.
    pub broken: Option<&'static str>,
}

/// The backend's limits before the cache's share, and the origin's
/// configuration on them.
fn base(peers: u32) -> (Limits, ServerConfig) {
    let limits = Limits::BASE
        .with_sockets_max(peers + 1 + CONNS)
        .with_buffers(4 * peers + 2 * CONNS)
        .with_buffer_size(LARGE)
        .with_small_buffer_size(SMALL)
        // A client's operation and close each; the origin's; the timer.
        .with_ops_max(2 * peers + CONNS + 1 + 1);
    let server = ServerConfig::builder(
        Sock::new(peers),
        CONNS,
        peers + 1,
        4 * peers,
        LARGE,
        SERVER_AT,
    )
    .head_max(SMALL)
    .objects_max(8)
    .checksum(|bytes: &[u8]| longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(bytes)))
    .build()
    .expect("the origin's configuration");
    (limits, server)
}

/// The cache of `plan`, over TLS if `tls`.
fn sizes(plan: &Plan, tls: bool) -> CacheSizes {
    let sizes = CacheSizes::new(plan.conns, plan.store)
        .with_token_base(CACHE_AT)
        .with_fills(plan.fills)
        .with_origins(1, CONNS, plan.fills.requests() + RELAYS)
        .with_uploads(plan.uploads.0, plan.uploads.1)
        .with_upload_ns(plan.upload_ns)
        .with_window(plan.window)
        .with_head_ns(plan.head_ns)
        .with_answer_ns(plan.answer_ns)
        .with_shards(plan.shards);
    if tls {
        sizes.with_tls()
    } else {
        sizes
    }
}

impl Stage {
    /// A cache of `plan` in front of the origin, serving TLS if `tls`,
    /// and its clients of the same kind.
    pub fn new(plan: Plan, tls: bool) -> Stage {
        let (before, server_config) = base(plan.peers);
        let (limits, config) = CacheConfig::plan(before, sizes(&plan, tls)).expect("the plan");
        assert_eq!(config.tls(), tls);
        let mut io = SimIo::new(limits, plan.seed, plan.faults);
        let mut server = Server::new(server_config);
        assert_eq!(server.start(&mut io, ORIGIN_ADDR).unwrap(), ORIGIN_ADDR);
        let mut s3 = origin((&limits, &config), 0, client, ORIGIN_ADDR);
        s3.start(&mut io);
        let origins = vec![Origin::new("bucket", s3)];
        let id = identity();
        let mut cache = Cache::new(config, &limits, origins).unwrap().trusting();
        if tls {
            let setup = ServerSetup::new(&[&id.cert], &id.key).expect("the cache's setup");
            cache = cache.with_tls(setup).expect("planned for TLS");
        }
        assert_eq!(cache.secured(), tls);
        assert_eq!(cache.listen(&mut io, ADDR).unwrap(), ADDR);
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .expect("the rig's timer");
        let mut stage = Stage {
            io,
            cache,
            server,
            clients: Vec::new(),
            out: Completions::new(64),
            id,
            tls,
            unowned: 0,
            broken: None,
        };
        for i in 0..plan.peers {
            let made = if tls {
                stage.tls_client(i, &[])
            } else {
                stage.plain_client(i)
            };
            stage.clients.push(made);
        }
        stage
    }

    /// A plain client in place `i`.
    pub fn plain_client(&self, i: u32) -> Client {
        let bufs = (BufId::new(4 * i), BufId::new(4 * i + 1));
        Client::Plain(Peer::new(
            Sock::new(i),
            bufs,
            PEERS_AT + u64::from(i) * PEER_TOKENS,
        ))
    }

    /// A TLS client in place `i`, trusting the cache's certificate, or
    /// `roots` if any are given.
    pub fn tls_client(&self, i: u32, roots: &[&[u8]]) -> Client {
        let own: &[&[u8]] = &[&self.id.cert];
        let roots = if roots.is_empty() { own } else { roots };
        let setup = ClientSetup::with_roots(roots).expect("the client's setup");
        let bufs = (BufId::new(4 * i), BufId::new(4 * i + 1));
        let tls = (BufId::new(4 * i + 2), BufId::new(4 * i + 3));
        let tokens = PEERS_AT + u64::from(i) * PEER_TOKENS;
        let peer = TlsPeer::new(Sock::new(i), bufs, (tls, LARGE), tokens, setup);
        Client::Tls(Box::new(peer))
    }

    /// Store `body` at `key` at the origin: its ETag, quotes and all.
    pub fn put(&mut self, key: &str, body: &[u8]) -> String {
        let target = format!("/{key}");
        let etag = self.server.store_object(&target, body).expect("stored");
        String::from_utf8(etag.to_vec()).unwrap()
    }

    /// Start client `i`: send `request`, wait for `expect` bytes.
    pub fn start(&mut self, i: usize, request: &[u8], expect: usize) {
        match &mut self.clients[i] {
            Client::Plain(p) => p.start(&mut self.io, ADDR, request, expect as u32),
            Client::Tls(p) => p.start(&mut self.io, ADDR, request, expect as u32),
        }
    }

    /// Start client `i` to stop reading after `stall_at` bytes.
    pub fn start_stalling(&mut self, i: usize, request: &[u8], stall_at: u32) {
        match &mut self.clients[i] {
            Client::Plain(p) => p.start_stalling(&mut self.io, ADDR, request, stall_at),
            Client::Tls(p) => p.start_stalling(&mut self.io, ADDR, request, stall_at),
        }
    }

    /// One tick, its completions handed out, the cache polled.
    pub fn step(&mut self) {
        self.io
            .tick(true, &mut self.out)
            .expect("the simulator can go no further");
        while let Some(c) = self.out.pop() {
            if c.token().get() == HEARTBEAT {
                self.io
                    .submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                    .expect("the rig's timer");
            } else if !self.cache.on_completion(&mut self.io, c)
                && !self
                    .clients
                    .iter_mut()
                    .any(|p| p.on_completion(&mut self.io, c))
                && !self.server.on_completion(&mut self.io, c)
            {
                self.unowned += 1;
            }
            self.check();
        }
        let now = self.io.now_ns();
        self.cache.poll(&mut self.io, now);
        self.check();
    }

    fn check(&mut self) {
        if let Err(broken) = self.cache.audit() {
            self.broken = self.broken.or(Some(broken.what()));
        }
    }

    /// Whether every client is done or not started and the cache owes
    /// nothing.
    pub fn settled(&self) -> bool {
        let done = |p: &Client| p.done() || p.idle();
        self.clients.iter().all(done) && self.cache.at_rest()
    }

    /// Step until settled, or fail after `steps`.
    pub fn run(&mut self, steps: u32) {
        for _ in 0..steps {
            if self.settled() {
                return;
            }
            self.step();
            assert_eq!(self.broken, None, "the cache's books disagree");
            assert_eq!(self.unowned, 0, "a completion nobody's");
        }
        panic!("not settled after {steps} steps");
    }

    /// Step until `ns` more of the backend's time have passed.
    pub fn wait(&mut self, ns: u64) {
        let until = self.io.now_ns() + ns;
        while self.io.now_ns() < until {
            self.step();
            assert_eq!(self.broken, None, "the cache's books disagree");
        }
    }

    /// What client `i` received: over TLS, the plaintext.
    pub fn received(&mut self, i: usize) -> Vec<u8> {
        match &self.clients[i] {
            Client::Plain(p) => p.received(&mut self.io).to_vec(),
            Client::Tls(p) => p.received(&mut self.io).to_vec(),
        }
    }

    /// Whether every chunk is free once the store has forgotten the
    /// objects at `keys`: nobody but the store held one.
    pub fn let_go(&mut self, keys: &[&str]) -> bool {
        let (store, x) = self.cache.store_mut();
        for key in keys {
            let _: bool = store.forget(x, Path::new(0, key.as_bytes()));
        }
        let memory = store.config().memory() as usize;
        self.cache.extents().free_count() == memory
    }
}
