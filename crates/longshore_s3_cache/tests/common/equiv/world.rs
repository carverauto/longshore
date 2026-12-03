// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The world of a run: a cache with every mode, a memory tier small
//! enough to evict and a disk tier with its log, in front of the in-tree
//! origin, on one simulated backend; two clients of the cache and one
//! that writes around it. Every step is one tick with its completions
//! handed out, the origin's history read after each of the origin's, and
//! the cache's books checked after each poll.
//!
//! The backend's shares, none overlapping:
//!
//! | whose        | sockets                  | buffers              | tokens from |
//! |--------------|--------------------------|----------------------|-------------|
//! | the clients  | `0..PEERS`               | large, two each      | `PEERS_AT`  |
//! | the origin   | `PEERS`, and its conns   | large, two a conn    | `SERVER_AT` |
//! | the cache    | its plan's               | its plan's           | `CACHE_AT`  |

use super::history::{History, Stamp};
use super::ops::Pending;
use super::{Books, Tally, BLOCK, KEYS, MODES, MS};
use crate::peer::{Peer, PEER_TOKENS};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::{DiskConfig, Faults, SimIo};
use longshore_http_client::client::ClientConfig;
use longshore_http_client::server::{Behavior, Server, ServerConfig};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::modes::{Modes, ModesSizes};
use longshore_s3_cache::store::{DiskFiles, StoreEvent, StoreSizes};
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes, Event, Origin};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

pub const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 9)), 9000);
pub const ORIGIN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);
/// Two clients of the cache, and one that writes around it.
pub const PEERS: u32 = 3;
/// A client's buffers: the largest object and a head.
pub const LARGE: u32 = 2 * BLOCK + 4096 + 4096;
const SMALL: u32 = 4096;
/// The cache's store's connections to the origin, and the origin's own:
/// one more, for the client that writes around the cache.
const CONNS: u32 = 4;
const SERVER_CONNS: u32 = CONNS + 1;
/// Chunks in memory: fewer than two clients' reads of the largest
/// objects of every key hold, so that blocks are evicted to disk.
const MEMORY: u32 = 6;
const DISK: u32 = 8;
const PEERS_AT: u64 = 1 << 40;
const CACHE_AT: u64 = 2 << 40;
const SERVER_AT: u64 = 3 << 40;
pub const HEARTBEAT: u64 = 1 << 50;
/// The rig's timer: the most time a step takes when nothing else is
/// due. The cache keeps a timer of its own for what it waits for.
const BEAT_NS: u64 = 10 * MS;
/// How long one attempt at the origin may take: a confirmation is at
/// most this late when the cache stamps it.
pub const REQUEST_NS: u64 = 200 * MS;

/// How the origin may misbehave, when a run lets it.
pub const BEHAVIORS: [Behavior; 9] = [
    Behavior::Status(503),
    Behavior::Status(500),
    Behavior::CloseBeforeResponse,
    Behavior::ApplyThenClose,
    Behavior::TruncateBody,
    Behavior::HalfRange,
    Behavior::IgnoreRange,
    Behavior::Stall,
    Behavior::GarbageHead,
];

pub struct World {
    pub io: SimIo,
    pub cache: Cache,
    pub server: Server,
    pub peers: Vec<Peer>,
    pub pending: Vec<Option<Pending>>,
    /// The token of an operation of a client that gave up on its
    /// request, still to be reported: the client waits for it before
    /// it starts another.
    pub stale: Vec<Option<u64>>,
    pub history: History,
    pub books: Books,
    pub tally: Tally,
    /// No network faults and no misbehaviour of the origin.
    pub clean: bool,
    pub step: u64,
    pub out: Completions,
    pub limits: Limits,
    pub config: CacheConfig,
    pub server_config: ServerConfig,
    /// The start of the cache's program, by number.
    pub start: u8,
}

/// The backend's limits with the cache's share, the cache's plan, and
/// the origin's configuration.
fn plan() -> (Limits, CacheConfig, ServerConfig) {
    let before = Limits::BASE
        .with_sockets_max(PEERS + 1 + SERVER_CONNS)
        .with_buffers(2 * PEERS + 2 * SERVER_CONNS)
        .with_buffer_size(LARGE)
        .with_small_buffer_size(SMALL)
        .with_ops_max(2 * PEERS + SERVER_CONNS + 1 + 1);
    let server = ServerConfig::builder(
        Sock::new(PEERS),
        SERVER_CONNS,
        PEERS + 1,
        2 * PEERS,
        LARGE,
        SERVER_AT,
    )
    .head_max(SMALL)
    .objects_max(8)
    .build()
    .expect("the origin's configuration");
    let store = StoreSizes::new(MEMORY, 16)
        .with_block(BLOCK)
        .with_key_max(16)
        .with_disk(DISK, 1)
        .with_disk_ops(2, 2)
        .with_log();
    let fills = FillSizes::new(4, 64).with_room(64);
    let sizes = CacheSizes::new(4, store)
        .with_token_base(CACHE_AT)
        .with_fills(fills)
        .with_origins(1, CONNS, fills.requests() + 4)
        .with_window(2)
        .with_head_ns(2_000 * MS)
        .with_answer_ns(2_000 * MS);
    let (limits, config) = CacheConfig::plan(before, sizes).expect("the cache's plan");
    (limits, config, server)
}

/// The cache's store of its origin, as planned.
fn origin(limits: &Limits, config: &CacheConfig) -> S3 {
    let http = config
        .origin_client(limits, 0)
        .expect("an origin planned")
        .max_age_ns(60_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(REQUEST_NS)
        .zero_copy_min(4096);
    let http: ClientConfig = http.build().expect("the client's configuration");
    let credentials = Credentials::new("AKIDEXAMPLE", "secret").expect("credentials");
    let (host, region) = ("bucket.objects.test".into(), "us-test-1".into());
    let config = Config::new(
        Vendor::S3,
        host,
        region,
        credentials,
        http,
        Endpoint::Fixed(ORIGIN),
    )
    .with_requests_max(config.origin_requests())
    .with_attempts_max(2)
    .with_backoff_ns(100 * MS)
    .with_backoff_max_ns(800 * MS);
    S3::new(config)
}

impl World {
    pub fn new(seed: u64, faults: Faults, clean: bool) -> World {
        let (limits, config, server_config) = plan();
        let mut io = SimIo::new(limits, seed, faults);
        io.setup_disk(
            DiskConfig::BASE
                // A log renamed over is kept until its directory is synced.
                .with_max_files(16)
                .with_max_dirs(2)
                .with_max_bytes_per_file((DISK as usize + 2) * BLOCK as usize)
                .with_max_name_len(64)
                .with_sector_size(4096),
        );
        let mut server = Server::new(server_config);
        assert_eq!(server.start(&mut io, ORIGIN).unwrap(), ORIGIN);
        let cache = build(&mut io, (&limits, &config), 0);
        let peer = |i: u32| {
            let bufs = (BufId::new(2 * i), BufId::new(2 * i + 1));
            Peer::new(Sock::new(i), bufs, PEERS_AT + u64::from(i) * PEER_TOKENS)
        };
        World {
            io,
            cache,
            server,
            peers: (0..PEERS).map(peer).collect(),
            pending: (0..PEERS).map(|_| None).collect(),
            stale: vec![None; PEERS as usize],
            history: History::new(KEYS.len()),
            books: Books::new(),
            tally: Tally::default(),
            clean,
            step: 0,
            out: Completions::new(64),
            limits,
            config,
            server_config,
            start: 0,
        }
    }

    /// Now, by the harness's step and the backend's clock.
    pub fn now(&self) -> Stamp {
        Stamp {
            step: self.step,
            ns: self.io.now_ns(),
        }
    }

    /// One tick, its completions handed out, the cache polled; the
    /// origin's history read after each of its completions, the cache's
    /// books after the poll; then every request that ended judged.
    pub fn step(&mut self) -> Result<(), String> {
        self.io
            .tick(true, &mut self.out)
            .map_err(|e| format!("the simulator can go no further: {e:?}"))?;
        self.step += 1;
        while let Some(c) = self.out.pop() {
            let io = &mut self.io;
            if c.token().get() == HEARTBEAT {
                beat(io);
            } else if let Some(i) = self.stale.iter().position(|t| *t == Some(c.token().get())) {
                self.stale[i] = None;
            } else if !self.cache.on_completion(io, c)
                && !self.peers.iter_mut().any(|p| p.on_completion(io, c))
            {
                if !self.server.on_completion(io, c) {
                    return Err(format!("a completion nobody's: {c:?}"));
                }
                let now = self.now();
                self.history.poll(&self.server, &KEYS, now);
            }
        }
        let now = self.io.now_ns();
        self.cache.poll(&mut self.io, now);
        self.audit()?;
        while let Some(event) = self.cache.next_event() {
            if event != Event::Store(StoreEvent::DiskReady) {
                return Err(format!("the cache reported {event:?}"));
            }
            self.books.ready = true;
        }
        self.finish()
    }

    fn audit(&self) -> Result<(), String> {
        self.cache
            .audit()
            .map_err(|broken| format!("the cache's books disagree: {}", broken.what()))
    }

    /// Step until the disk tier is ready.
    pub fn disk_ready(&mut self) -> Result<(), String> {
        for _ in 0..2_000 {
            if self.books.ready {
                return Ok(());
            }
            self.step()?;
        }
        Err("the disk tier did not come to be ready".into())
    }

    /// The cache's process is killed, and so is the origin's on the same
    /// backend; both start again, the origin holding what it held and
    /// the cache with its disk tier and its log as they were. What was
    /// in flight is lost.
    pub fn restart(&mut self) -> Result<(), String> {
        let now = self.now();
        self.history.poll(&self.server, &KEYS, now);
        self.io.process_exit();
        self.start = self.start.wrapping_add(1);
        self.server = Server::new(self.server_config);
        assert_eq!(self.server.start(&mut self.io, ORIGIN).unwrap(), ORIGIN);
        for (k, key) in KEYS.iter().enumerate() {
            if let Some(bytes) = self.history.current(k) {
                let stored = self.server.store_object(&format!("/{key}"), bytes);
                assert!(stored.is_some(), "the origin holds {key} again");
                // Its bytes only: what described it is not stored again.
                self.history.stored_again(k);
            }
        }
        let planned = (&self.limits, &self.config);
        self.cache = build(&mut self.io, planned, self.start);
        for i in 0..self.peers.len() {
            let p = self.peers[i];
            self.peers[i] = Peer::new(p.sock, (p.tx, p.rx), p.token_base);
            self.pending[i] = None;
            self.stale[i] = None;
        }
        (self.books.ready, self.books.restart) = (false, now.step);
        self.tally.restarts += 1;
        // A notice in flight is lost with the cache's process.
        for span in self.books.noticing.iter_mut().flatten() {
            span.1 = span.1.min(now.step);
        }
        self.disk_ready()
    }
}

/// The rig's timer, again.
fn beat(io: &mut SimIo) {
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: BEAT_NS })
        .expect("the rig's timer");
}

/// A cache as planned, listening, with every mode and its disk tier
/// opened as start `start` of its program; the rig's timer set.
fn build(io: &mut SimIo, (limits, config): (&Limits, &CacheConfig), start: u8) -> Cache {
    let mut s3 = origin(limits, config);
    s3.start(io);
    let cache = Cache::new(*config, limits, vec![Origin::new("bucket", s3)]).unwrap();
    let mut modes = Modes::new(ModesSizes::new(8));
    modes
        .load(MODES.as_bytes())
        .expect("a mode file that reads");
    let mut cache = cache.trusting().with_modes(modes);
    assert_eq!(cache.listen(io, ADDR).unwrap(), ADDR);
    let files = DiskFiles::new(&["/tier.cache"]).with_log("/tier.log", [0xb0; 16], [start + 1; 16]);
    cache.open_disk(io, &files).expect("the disk tier opens");
    beat(io);
    cache
}
