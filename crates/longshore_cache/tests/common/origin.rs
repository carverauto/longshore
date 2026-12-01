// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A store, the S3 client that fills it and the origin that client asks,
//! on one simulated backend. The origin holds what a test put there
//! through the client, so its ETags, ranges and checksums are the
//! server's own and nothing here says what an answer is.
//!
//! The backend's shares, none overlapping:
//!
//! | whose        | sockets            | buffers                        | tokens from |
//! |--------------|--------------------|--------------------------------|-------------|
//! | the origin   | 0, `1..=CONNS`     | large `0..2 * CONNS`           | `SERVER_AT` |
//! | the rig      |                    | large `TX`, what `put` sends   | `HEARTBEAT` |
//! | the client   | `CONNS + 1..`      | small, one head a connection   | `S3_AT`     |
//! | the store    |                    | block-aligned, one a chunk     | `STORE_AT`  |

use longshore_cache::store::{Store, StoreConfig, StoreSizes, BLOCK_MIN};
use longshore_common::io::extents::Extents;
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::client::ClientConfig;
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3::creds::Credentials;
use longshore_s3::report::{End, Limit, Put};
use longshore_s3::s3::{Config, Done, Endpoint, Outcome, Vendor, S3};
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// Bytes of a block, and so of a memory chunk, of [`World::new`]'s store.
pub const BLOCK: u32 = BLOCK_MIN;
/// The largest object the origin takes: sixteen blocks.
pub const OBJECT_MOST: u32 = 16 * BLOCK;
/// Objects the origin holds at once.
pub const OBJECTS: u32 = 16;
/// Objects the store of [`World::new`] knows at once.
pub const PATHS: u32 = 16;
/// Connections the client opens at most, and the origin serves.
pub const CONNS: u32 = 12;
/// Operations a test may have at the client at once. The client has one
/// slot more, so that [`World::put`] and [`World::erase`] always find one.
pub const REQUESTS: u32 = 12;
/// Requests an operation may send, the first counted, at most.
pub const ATTEMPTS: u32 = 4;
/// The longest head either side reads.
pub const HEAD_MAX: u32 = 8192;
pub const MS: u64 = 1_000_000;
/// How long the client gives one request.
pub const REQUEST_TIMEOUT_NS: u64 = 1_000 * MS;
/// How often the client hears the time.
pub const HEARTBEAT_NS: u64 = 10 * MS;
/// Where the origin listens.
pub const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);

/// The first backend token of the client's connections, eight each.
pub const S3_AT: u64 = 1 << 40;
/// The first backend token of the origin's connections, eight each.
pub const SERVER_AT: u64 = 2 << 40;
/// The first backend token of the store's disk tier, if it has one.
pub const STORE_AT: u64 = 3 << 40;
/// The backend token of the rig's timer.
pub const HEARTBEAT: u64 = 1 << 50;

/// The client's tokens from here up are the rig's own; a test's are below.
pub const OWN: u64 = 1 << 62;
const PUT: u64 = OWN;
const ERASE: u64 = OWN + 1;

/// The large buffer [`World::put`] sends from.
pub const TX: BufId = BufId::new(2 * CONNS);
/// Steps [`World::done`], [`World::put`] and [`World::erase`] wait.
pub const STEPS: u32 = 20_000;
/// Times [`World::put`] and [`World::erase`] ask again when faults ate
/// every attempt of one operation.
const TRIES: u32 = 8;

/// The backend's limits before the store's share, and the origin's
/// configuration on them.
fn base() -> (Limits, ServerConfig) {
    let limits = Limits::BASE
        // The listener, then the origin's connections, then the client's.
        .with_sockets_max(1 + 2 * CONNS)
        .with_buffers(2 * CONNS + 1)
        .with_buffer_size(OBJECT_MOST)
        .with_small_buffers(CONNS)
        .with_small_buffer_size(HEAD_MAX)
        // The client's `3 * CONNS`, the origin's `CONNS + 1`, the timer.
        .with_ops_max(4 * CONNS + 2);
    let server = ServerConfig::builder(Sock::new(0), CONNS, 1, 0, OBJECT_MOST, SERVER_AT)
        .head_max(HEAD_MAX)
        .objects_max(OBJECTS)
        // Checked when an object is stored, and returned when it is
        // read, as Amazon S3 does.
        .checksum(|bytes: &[u8]| {
            longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(bytes))
        })
        .build()
        .expect("the origin's configuration");
    (limits, server)
}

/// The client's configuration: a response body is refused past `block`
/// bytes, since the client is told no other length of the chunk it
/// receives into.
pub fn client(limits: &Limits, block: u32) -> Config {
    let http = ClientConfig::builder(CONNS, 1 + CONNS, limits.buffers(), block, S3_AT)
        .head_max(HEAD_MAX)
        .max_age_ns(60_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(REQUEST_TIMEOUT_NS)
        .zero_copy_min(4096)
        .build()
        .expect("the client's configuration");
    let credentials = Credentials::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY")
        .expect("credentials");
    let (host, region) = ("bucket.objects.test".into(), "us-test-1".into());
    Config::new(
        Vendor::S3,
        host,
        region,
        credentials,
        http,
        Endpoint::Fixed(ADDR),
    )
    .with_requests_max(REQUESTS + 1)
    .with_attempts_max(ATTEMPTS)
    .with_backoff_ns(100 * MS)
    .with_backoff_max_ns(800 * MS)
    .with_require_checksums(true)
}

pub struct World {
    pub io: SimIo,
    pub limits: Limits,
    pub config: StoreConfig,
    pub store: Store,
    pub x: Extents,
    pub s3: S3,
    pub server: Server,
    pub out: Completions,
    /// Operations of the test that ended while the rig waited for one of
    /// its own: [`World::poll`] gives them first.
    pub stash: VecDeque<Done>,
}

impl World {
    /// A store of `chunks` memory chunks of [`BLOCK`] bytes that knows
    /// [`PATHS`] objects, a client and the origin, on a backend with
    /// `faults` seeded with `seed`.
    pub fn new(seed: u64, faults: Faults, chunks: u32) -> World {
        let sizes = StoreSizes::new(chunks, PATHS).with_block(BLOCK);
        World::with_sizes(seed, faults, sizes)
    }

    /// The same around a store of `sizes`, its tokens moved to
    /// [`STORE_AT`]. The client takes a body of up to one block of
    /// `sizes`, which is at most [`OBJECT_MOST`].
    pub fn with_sizes(seed: u64, faults: Faults, sizes: StoreSizes) -> World {
        let (before, server_config) = base();
        let (limits, config) =
            StoreConfig::plan(before, sizes.with_token_base(STORE_AT)).expect("the store's plan");
        assert!(config.block() <= OBJECT_MOST, "a block the origin can hold");
        let mut io = SimIo::new(limits, seed, faults);
        let mut server = Server::new(server_config);
        let bound = server.start(&mut io, ADDR).expect("the origin listens");
        assert_eq!(bound, ADDR);
        let mut s3 = S3::new(client(&limits, config.block()));
        s3.start(&mut io);
        let timer = Op::Timeout {
            nanos: HEARTBEAT_NS,
        };
        io.submit(Token::new(HEARTBEAT), timer)
            .expect("the rig's timer");
        World {
            io,
            limits,
            config,
            store: Store::new(config, &limits),
            x: config.extents(&limits),
            s3,
            server,
            out: Completions::new(64),
            stash: VecDeque::with_capacity(64),
        }
    }

    /// One tick of the backend. Each completion goes to the store, else
    /// to the client, else to the origin, and one that is nobody's is a
    /// panic; the rig's timer tells the client the time.
    pub fn step(&mut self) {
        self.io
            .tick(true, &mut self.out)
            .expect("the simulator can go no further");
        while let Some(c) = self.out.pop() {
            if c.token().get() == HEARTBEAT {
                self.s3.tick(&mut self.io);
                let timer = Op::Timeout {
                    nanos: HEARTBEAT_NS,
                };
                self.io
                    .submit(Token::new(HEARTBEAT), timer)
                    .expect("the rig's timer");
            } else if !self.store.on_completion(&mut self.io, &mut self.x, c)
                && !self.s3.on_completion(&mut self.io, c)
            {
                let owned = self.server.on_completion(&mut self.io, c);
                assert!(owned, "a completion that is nobody's: {c:?}");
            }
        }
    }

    /// The next operation of the test that has ended, if one has: those
    /// that ended while the rig waited for its own first. A test that
    /// polls the client itself misses the ones kept here.
    pub fn poll(&mut self) -> Option<Done> {
        self.stash.pop_front().or_else(|| self.s3.poll())
    }

    /// Step until an operation of the test has ended.
    pub fn done(&mut self) -> Done {
        for _ in 0..STEPS {
            if let Some(done) = self.poll() {
                return done;
            }
            self.step();
        }
        panic!("no operation ended in {STEPS} steps");
    }

    /// Step until the rig's own operation `token` has ended, keeping what
    /// else ends meanwhile.
    fn own(&mut self, token: u64) -> Outcome {
        for _ in 0..STEPS {
            while let Some(done) = self.s3.poll() {
                if done.token() == token {
                    return done.outcome();
                }
                self.stash.push_back(done);
            }
            self.step();
        }
        panic!("the rig's own operation did not end in {STEPS} steps");
    }

    /// Store `body` at `key` at the origin, through the client, and step
    /// until it is there. The object's ETag, as an answer about it gives
    /// it: with its quotes.
    pub fn put(&mut self, key: &str, body: &[u8]) -> Vec<u8> {
        assert!(body.len() <= OBJECT_MOST as usize, "an object too large");
        let limit = Limit::new(ATTEMPTS, None);
        for _ in 0..TRIES {
            // Again each time: a fault may have flipped a bit of it.
            self.io.buf(TX)[..body.len()].copy_from_slice(body);
            let len = body.len() as u32;
            self.s3
                .put(&mut self.io, PUT, key, TX, len, &Put::default(), limit)
                .expect("a slot for the rig's own operation");
            let Outcome::Report(report) = self.own(PUT) else {
                panic!("a put ends with a report");
            };
            if let End::Answered(answer) = report.end() {
                if answer.status() == 200 {
                    let etag = answer.etag().expect("the origin names what it stored");
                    return etag.as_bytes().to_vec();
                }
            }
        }
        panic!("{key} was not stored in {TRIES} tries");
    }

    /// Delete the object at `key` at the origin, through the client, and
    /// step until it is gone.
    pub fn erase(&mut self, key: &str) {
        for _ in 0..TRIES {
            self.s3
                .erase(&mut self.io, ERASE, key)
                .expect("a slot for the rig's own operation");
            if self.own(ERASE) == Outcome::Erased {
                return;
            }
        }
        panic!("{key} was not erased in {TRIES} tries");
    }
}

/// `len` bytes that `seed` and each byte's place decide: two seeds give
/// two bodies, and no two blocks of one body are alike.
pub fn body(seed: u8, len: usize) -> Vec<u8> {
    // The top byte of a product with an odd constant: every bit of the
    // place and of the seed reaches it.
    let byte = |at: usize| {
        let mixed = (at as u64 ^ (u64::from(seed) << 56)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (mixed >> 56) as u8
    };
    (0..len).map(byte).collect()
}
