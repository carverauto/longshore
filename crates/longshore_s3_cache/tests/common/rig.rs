// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache and its clients on one simulated backend. Every step is one
//! tick with its completions handed out and the cache polled; the cache's
//! books are checked after each.
//!
//! The cache has one origin, the bucket `bucket`, whose store points at
//! an address nobody listens at: a rig serves what a test put in the
//! cache's store itself ([`Rig::warm`]), and what the cache answers on
//! its own. `tests/common/front.rs` puts an origin behind it.

use super::peer::{Peer, PEER_TOKENS};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::client::ClientConfigBuilder;
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::store::{Path, StoreSizes, BLOCK_MIN};
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes, Origin, Stopper};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

pub const MS: u64 = 1_000_000;
/// Where the cache listens, and where its origin would be.
pub const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 9)), 9000);
pub const ORIGIN_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);
/// The clients' buffers, and the cache's small ones.
pub const BUF: u32 = 4096;
pub const HEAD: u32 = 1024;
/// The store's block, and its chunks in memory.
pub const BLOCK: u32 = BLOCK_MIN;
pub const CHUNKS: u32 = 4;
/// The clients' tokens, the cache's, and the rig's own timer.
const PEERS_AT: u64 = 1 << 40;
const CACHE_AT: u64 = 2 << 40;
const HEARTBEAT: u64 = 1 << 50;
const WAKE: u64 = HEARTBEAT + 1;

/// A request with no body, kept alive, for a bucket the cache does not
/// know: refused 403.
pub const GET: &[u8] = b"GET /elsewhere/key HTTP/1.1\r\nHost: cache.test\r\n\r\n";
/// The same, asking the cache to close behind its answer.
pub const GET_CLOSE: &[u8] =
    b"GET /elsewhere/key HTTP/1.1\r\nHost: cache.test\r\nConnection: close\r\n\r\n";

/// The cache's 403, whole.
pub const DENIED: &str = "HTTP/1.1 403 Forbidden\r\n\
Content-Type: application/xml\r\n\
Content-Length: 111\r\n\
\r\n\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<Error><Code>AccessDenied</Code><Message>Access Denied</Message></Error>";

/// [`DENIED`] with `Connection: close`.
pub fn denied_closing() -> String {
    DENIED.replacen("\r\n\r\n", "\r\nConnection: close\r\n\r\n", 1)
}

/// The ETag [`Rig::warm`] gives an object.
pub const ETAG: &str = "\"0123456789abcdef0123456789abcdef\"";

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
    let store = StoreSizes::new(CHUNKS, 4).with_block(BLOCK);
    let sizes = CacheSizes::new(conns, store)
        .with_token_base(CACHE_AT)
        .with_fills(FillSizes::new(1, conns * 4))
        .with_origins(1, 1, 1);
    CacheConfig::plan(base, sizes).expect("the rig's plan")
}

/// The store of origin `n` of a cache planned as `config` on `limits`,
/// as `client` sets its HTTP client up, asking `host` at `addr`.
pub fn origin(
    (limits, config): (&Limits, &CacheConfig),
    n: u16,
    client: fn(ClientConfigBuilder) -> ClientConfigBuilder,
    addr: SocketAddr,
) -> S3 {
    let http = client(config.origin_client(limits, n).expect("an origin planned"))
        .build()
        .expect("the client's configuration");
    let credentials = Credentials::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY")
        .expect("credentials");
    let (host, region) = ("bucket.objects.test".into(), "us-test-1".into());
    let config = Config::new(
        Vendor::S3,
        host,
        region,
        credentials,
        http,
        Endpoint::Fixed(addr),
    )
    .with_requests_max(config.origin_requests())
    .with_attempts_max(2)
    .with_backoff_ns(100 * MS)
    .with_backoff_max_ns(800 * MS)
    .with_require_checksums(true);
    S3::new(config)
}

/// A client set up as the rig's are.
pub fn client(b: ClientConfigBuilder) -> ClientConfigBuilder {
    b.max_age_ns(60_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(1_000 * MS)
        .zero_copy_min(4096)
}

/// The cache `config` plans on `limits`, its one origin's store started.
pub fn cache(io: &mut SimIo, limits: &Limits, config: &CacheConfig) -> Cache {
    let mut s3 = origin((limits, config), 0, client, ORIGIN_ADDR);
    s3.start(io);
    let origins = vec![Origin::new("bucket", s3)];
    // The rig's clients sign nothing.
    Cache::new(*config, limits, origins)
        .expect("the rig's cache")
        .trusting()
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
    pub fn new(mut io: SimIo, config: &CacheConfig, limits: &Limits, peers: u32) -> Rig {
        let cache = cache(&mut io, limits, config);
        Rig::build(io, cache, peers)
    }

    /// As [`Rig::new`], the cache heeding `stopper`.
    pub fn stoppable(
        mut io: SimIo,
        config: &CacheConfig,
        limits: &Limits,
        stopper: &Stopper,
    ) -> Rig {
        let cache = cache(&mut io, limits, config).with_stopper(stopper);
        let mut rig = Rig::build(io, cache, limits.buffers() / 2);
        rig.io
            .submit(Token::new(WAKE), Op::AwaitWake)
            .expect("the rig's wait for a wake");
        rig
    }

    /// A rig around `cache`, which it starts listening, beside `peers`
    /// clients that have not started.
    pub fn build(mut io: SimIo, mut cache: Cache, peers: u32) -> Rig {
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
        Rig::new(SimIo::new(limits, seed, faults), &config, &limits, peers)
    }

    /// A rig whose every decision is asked of `chooser`.
    pub fn chosen(chooser: Chooser, faults: Faults, peers: u32, conns: u32) -> Rig {
        let (limits, config) = limits(peers, conns);
        let io = SimIo::with_chooser(limits, 1, faults, chooser);
        Rig::new(io, &config, &limits, peers)
    }

    /// Put `body` in the cache's store as the object `key` of the bucket
    /// at [`ETAG`], every block of it in memory, as if it had been
    /// fetched, and described by no line but its ETag: no origin is
    /// asked.
    pub fn warm(&mut self, key: &str, body: &[u8]) {
        let (store, x) = self.cache.store_mut();
        let path = Path::new(0, key.as_bytes());
        let object = (ETAG.as_bytes(), body.len() as u64);
        let version = store.learn(x, path, object, 0).expect("learned");
        let none: [(&[u8], &[u8]); 0] = [];
        assert!(store.describe(path, version, none));
        for (n, bytes) in body.chunks(BLOCK as usize).enumerate() {
            let chunk = store.take(x).expect("a chunk");
            self.io.buf(chunk.buf())[..bytes.len()].copy_from_slice(bytes);
            store
                .insert(x, path, (version, n as u32), chunk)
                .expect("kept");
            let _: bool = store.release(x, chunk);
        }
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
            self.check();
        }
        let now = self.io.now_ns();
        self.cache.poll(&mut self.io, now);
        self.check();
        true
    }

    fn check(&mut self) {
        if let Err(broken) = self.cache.audit() {
            self.broken = self.broken.or(Some(broken.what()));
        }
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
