// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache in front of an origin, with its clients, on one backend the
//! caller builds: the in-tree server is the origin, listening on loopback
//! beside the cache, and the cache's own S3 store fetches from it. What
//! the origin holds a check puts there directly, so its ETags and
//! checksums are the server's own. Every step is one turn of the backend
//! with its completions handed out and the cache polled; the cache's
//! books are checked after each.
//!
//! The backend's shares, none overlapping: the clients' sockets from 0
//! and two large buffers each; the origin's listener after them, its
//! connections and two large buffers each; then the cache's, as its plan
//! adds them.

use super::peer::{Peer, PEER_TOKENS};
use super::{fail, must, some};
use crate::fill::FillSizes;
use crate::store::{DiskFiles, StoreEvent, StoreSizes, BLOCK_MIN};
use crate::{Cache, CacheConfig, CacheSizes, Event, Origin};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_file::FileError;
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

/// The store's block.
pub(super) const BLOCK: u32 = BLOCK_MIN;
/// A client's buffers: an answer of up to four blocks and its head.
const LARGE: u32 = 4 * BLOCK + 4096;
/// The origin's connections, and the cache's store's to it.
const CONNS: u32 = 4;
const SMALL: u32 = 4096;
const PEERS_AT: u64 = 1 << 40;
const CACHE_AT: u64 = 2 << 40;
const SERVER_AT: u64 = 3 << 40;
const HEARTBEAT: u64 = 1 << 50;
const MS: u64 = 1_000_000;
/// Where everything listens: loopback, at a port the kernel picks.
const LOOPBACK: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
/// How long one exchange may take on a real kernel.
const SETTLE: Duration = Duration::from_secs(20);

/// What a front holds.
#[derive(Clone, Copy)]
pub(super) struct Plan {
    pub(super) peers: u32,
    /// Chunks in memory.
    pub(super) chunks: u32,
    /// A disk tier of this many chunks, in a file under the given root.
    pub(super) disk: Option<u32>,
}

pub(super) struct Front<IO: Io> {
    pub(super) io: IO,
    pub(super) cache: Cache,
    pub(super) server: Server,
    peers: Vec<Peer>,
    out: Completions,
    /// Where the cache listens.
    at: SocketAddr,
}

/// The backend's limits before the cache's share, and the origin's
/// configuration on them.
fn base(peers: u32) -> (Limits, ServerConfig) {
    let limits = Limits::BASE
        .with_sockets_max(peers + 1 + CONNS)
        .with_buffers(2 * peers + 2 * CONNS)
        .with_buffer_size(LARGE)
        .with_small_buffer_size(SMALL)
        // A client's operation and close each; the origin's; the timer.
        .with_ops_max(2 * peers + 3 * CONNS + 2);
    let server = ServerConfig::builder(
        Sock::new(peers),
        CONNS,
        peers + 1,
        2 * peers,
        LARGE,
        SERVER_AT,
    )
    .head_max(SMALL)
    .objects_max(16)
    .checksum(|bytes: &[u8]| longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(bytes)))
    .build();
    (limits, must(server, "the origin's configuration"))
}

/// The cache's store of the origin at `addr`, as `config` plans it.
fn origin(limits: &Limits, config: &CacheConfig, addr: SocketAddr) -> S3 {
    let client = some(config.origin_client(limits, 0), "an origin planned")
        .max_age_ns(60_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(5_000 * MS)
        .build();
    let credentials = Credentials::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY");
    let config = Config::new(
        Vendor::S3,
        "bucket.objects.test".into(),
        "us-test-1".into(),
        some(credentials, "credentials"),
        must(client, "the origin client's configuration"),
        Endpoint::Fixed(addr),
    )
    .with_requests_max(config.origin_requests())
    .with_attempts_max(2)
    .with_backoff_ns(100 * MS)
    .with_backoff_max_ns(800 * MS)
    .with_require_checksums(true);
    S3::new(config)
}

impl<IO: Io> Front<IO> {
    /// A front as `plan` says, on a backend `make` builds, its disk tier
    /// (if any) in a file under `root`, a directory path ending in `/`.
    pub(super) fn new(make: &mut impl FnMut(Limits) -> IO, plan: Plan, root: &str) -> Front<IO> {
        let (before, server_config) = base(plan.peers);
        let fills = FillSizes::new(4, 64).with_room(64);
        let store = StoreSizes::new(plan.chunks, 16).with_block(BLOCK);
        let store = plan.disk.map_or(store, |chunks| store.with_disk(chunks, 1));
        let sizes = CacheSizes::new(plan.peers, store)
            .with_token_base(CACHE_AT)
            .with_fills(fills)
            .with_origins(1, CONNS, fills.requests() + 4);
        let (limits, config) = must(CacheConfig::plan(before, sizes), "the cache's plan");
        let mut io = make(limits);
        let mut server = Server::new(server_config);
        let origin_at = must(server.start(&mut io, LOOPBACK), "the origin listens");
        let mut s3 = origin(&limits, &config, origin_at);
        s3.start(&mut io);
        let origins = vec![Origin::new("bucket", s3)];
        let mut cache = must(Cache::new(config, &limits, origins), "the cache").trusting();
        // A backend that picks no port (the simulator) keeps the one it is
        // given: the cache then takes one of its own.
        let wanted = if origin_at.port() == 0 {
            SocketAddr::new(LOOPBACK.ip(), 9000)
        } else {
            LOOPBACK
        };
        let at = must(cache.listen(&mut io, wanted), "the cache listens");
        if plan.disk.is_some() {
            let file = format!("{root}tier.cache");
            let opened = cache.open_disk(&mut io, &DiskFiles::new(&[file.as_str()]));
            must(opened, "the disk tier's files are asked for");
        }
        let timer = io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS });
        must(timer, "the check's timer");
        let peer = |i: u32| {
            let bufs = (BufId::new(2 * i), BufId::new(2 * i + 1));
            Peer::new(Sock::new(i), bufs, PEERS_AT + u64::from(i) * PEER_TOKENS)
        };
        Front {
            io,
            cache,
            server,
            peers: (0..plan.peers).map(peer).collect(),
            out: Completions::new(64),
            at,
        }
    }

    /// One turn of the backend, its completions handed out, the cache
    /// polled.
    pub(super) fn step(&mut self) {
        must(self.io.tick(true, &mut self.out), "the backend turns");
        while let Some(c) = self.out.pop() {
            if c.token().get() == HEARTBEAT {
                let timer = Op::Timeout { nanos: 10 * MS };
                must(self.io.submit(Token::new(HEARTBEAT), timer), "the timer");
                continue;
            }
            let peers = &mut self.peers;
            let io = &mut self.io;
            let owned = self.cache.on_completion(io, c)
                || peers.iter_mut().any(|p| p.on_completion(io, c))
                || self.server.on_completion(io, c);
            if !owned {
                fail(format_args!("a completion nobody's: {c:?}"));
            }
            self.audit();
        }
        let now = self.io.now_ns();
        self.cache.poll(&mut self.io, now);
        self.audit();
    }

    fn audit(&self) {
        if let Err(broken) = self.cache.audit() {
            fail(format_args!(
                "the cache's books disagree: {}",
                broken.what()
            ));
        }
    }

    /// Step until `done` holds, or fail naming `what`.
    pub(super) fn until(&mut self, what: &str, mut done: impl FnMut(&mut Front<IO>) -> bool) {
        let started = Instant::now();
        while !done(self) {
            if started.elapsed() > SETTLE {
                fail(format_args!("{what}: not within {SETTLE:?}"));
            }
            self.step();
        }
    }

    /// Client `i` sends `request` and takes the answer: its head as text
    /// and its body.
    pub(super) fn ask(&mut self, i: usize, request: &[u8]) -> (String, Vec<u8>) {
        let at = self.at;
        self.peers[i].start(&mut self.io, at, request);
        self.until("an answer", |f| f.peers[i].done() && f.cache.at_rest());
        let got = must(self.peers[i].received(&mut self.io), "the exchange");
        let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") else {
            fail(format_args!("no whole head in {} bytes", got.len()));
        };
        let head = String::from_utf8_lossy(&got[..end + 4]).into_owned();
        (head, got[end + 4..].to_vec())
    }

    /// Step until the disk tier is ready, or say why it is off.
    pub(super) fn disk_ready(&mut self) -> Result<(), FileError> {
        let mut seen = None;
        self.until("the disk tier's start", |f| {
            seen = f.cache.next_event();
            seen.is_some()
        });
        match seen {
            Some(Event::Store(StoreEvent::DiskReady)) => Ok(()),
            Some(Event::Store(StoreEvent::DiskOff { why })) => Err(why),
            other => fail(format_args!("the disk tier's start: {other:?}")),
        }
    }

    /// Stop the cache, and step until it has stopped.
    pub(super) fn stop(&mut self) {
        self.cache.stop(&mut self.io);
        let mut stopped = false;
        self.until("the cache's stop", |f| {
            while let Some(event) = f.cache.next_event() {
                stopped |= event == Event::Stopped;
            }
            stopped && f.cache.at_rest()
        });
    }
}

/// `len` bytes that `seed` and each byte's place decide.
pub(super) fn body(seed: u8, len: usize) -> Vec<u8> {
    let byte = |at: usize| {
        let mixed = (at as u64 ^ (u64::from(seed) << 56)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (mixed >> 56) as u8
    };
    (0..len).map(byte).collect()
}

/// A GET of `key` of the bucket with `more` header lines, the cache asked
/// to close behind its answer.
pub(super) fn get(key: &str, more: &str) -> Vec<u8> {
    format!("GET /bucket/{key} HTTP/1.1\r\nHost: cache.test\r\nConnection: close\r\n{more}\r\n")
        .into_bytes()
}

/// A PUT of `body` at `key` of the bucket, the cache asked to close
/// behind its answer.
pub(super) fn put(key: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "PUT /bucket/{key} HTTP/1.1\r\nHost: cache.test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}
