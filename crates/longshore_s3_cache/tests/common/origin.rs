// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A store, the S3 clients that fill it and the server those clients
//! ask, on one simulated backend. The server holds what a test put there
//! through the first client, so its ETags, ranges and checksums are the
//! server's own and nothing here says what an answer is.
//!
//! A world has one client an origin of the cache: one, unless it is
//! built with more ([`World::with_origins`]). All ask the one server, so
//! the same key under two origins is two paths to the cache and one
//! object at the server; which client asked is read from the clients'
//! own counts, and from where an operation ended ([`World::poll_from`]).
//!
//! The backend's shares, none overlapping:
//!
//! | whose        | sockets            | buffers                        | tokens from |
//! |--------------|--------------------|--------------------------------|-------------|
//! | the server   | 0, `1..=CONNS`     | large `0..2 * CONNS`           | `SERVER_AT` |
//! | the rig      |                    | large `TX`, what `put` sends   | `HEARTBEAT` |
//! | the clients  | `CONNS + 1..`      | small, one head a connection   | `S3_AT`     |
//! | the store    |                    | block-aligned, one a chunk     | `STORE_AT`  |
//!
//! The clients share the `CONNS` sockets and heads past the server's,
//! each an equal part, and client `n` has the tokens from
//! `S3_AT + n * S3_EACH`.

use longshore_common::io::extents::Extents;
use longshore_common::io::{BufId, Completion, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::client::ClientConfig;
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3::creds::Credentials;
use longshore_s3::report::{End, Limit, Put};
use longshore_s3::s3::{Config, Done, Endpoint, Outcome, Vendor, S3};
use longshore_s3_cache::store::{Store, StoreConfig, StoreSizes, BLOCK_MIN};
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
/// Connections the clients open at most, all together, and the origin
/// serves: a world of one client gives it all of them.
pub const CONNS: u32 = 12;
/// Operations a test may have at a client at once. A client has one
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

/// The first backend token of the first client's connections, eight
/// each.
pub const S3_AT: u64 = 1 << 40;
/// How far apart the clients' first backend tokens are.
pub const S3_EACH: u64 = 1 << 32;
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

/// The configuration of the client of a world with one: a response
/// body is refused past `block` bytes, since the client is told no
/// other length of the chunk it receives into.
pub fn client(limits: &Limits, block: u32) -> Config {
    client_of(limits, block, (0, 1))
}

/// The configuration of client `nth` of `of`: its part of the sockets,
/// heads and tokens the clients share.
pub fn client_of(limits: &Limits, block: u32, (nth, of): (u32, u32)) -> Config {
    assert!(nth < of && of <= CONNS, "client {nth} of {of}");
    let (each, tokens) = (CONNS / of, S3_AT + u64::from(nth) * S3_EACH);
    let (sock, head) = (1 + CONNS + nth * each, limits.buffers() + nth * each);
    let http = ClientConfig::builder(each, sock, head, block, tokens)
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
    /// The client of each origin, by the origin's number in a path. The
    /// rig's own operations go through the first.
    pub origins: Vec<S3>,
    pub server: Server,
    pub out: Completions,
    /// Operations of the test that ended while the rig waited for one of
    /// its own, each with the client it ended at: [`World::poll`] gives
    /// them first.
    pub stash: VecDeque<(usize, Done)>,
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
        World::with_origins(seed, faults, sizes, 1)
    }

    /// The same with a client for each of `origins` origins, all asking
    /// the one server: each has an equal part of [`CONNS`] connections,
    /// and takes as many operations at once as the one of a world with
    /// one.
    pub fn with_origins(seed: u64, faults: Faults, sizes: StoreSizes, origins: u32) -> World {
        let (before, server_config) = base();
        let (limits, config) =
            StoreConfig::plan(before, sizes.with_token_base(STORE_AT)).expect("the store's plan");
        assert!(config.block() <= OBJECT_MOST, "a block the origin can hold");
        let mut io = SimIo::new(limits, seed, faults);
        let mut server = Server::new(server_config);
        let bound = server.start(&mut io, ADDR).expect("the origin listens");
        assert_eq!(bound, ADDR);
        let mut clients = Vec::with_capacity(origins as usize);
        for nth in 0..origins {
            let mut s3 = S3::new(client_of(&limits, config.block(), (nth, origins)));
            s3.start(&mut io);
            clients.push(s3);
        }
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
            origins: clients,
            server,
            out: Completions::new(64),
            stash: VecDeque::with_capacity(64),
        }
    }

    /// One tick of the backend. Each completion goes to the store, else
    /// to the client whose it is, else to the server, and one that is
    /// nobody's is a panic; the rig's timer tells every client the time.
    pub fn step(&mut self) {
        self.io
            .tick(true, &mut self.out)
            .expect("the simulator can go no further");
        while let Some(c) = self.out.pop() {
            if c.token().get() == HEARTBEAT {
                for s3 in &mut self.origins {
                    s3.tick(&mut self.io);
                }
                let timer = Op::Timeout {
                    nanos: HEARTBEAT_NS,
                };
                self.io
                    .submit(Token::new(HEARTBEAT), timer)
                    .expect("the rig's timer");
            } else if !self.store.on_completion(&mut self.io, &mut self.x, c)
                && !self.client_took(c)
            {
                let owned = self.server.on_completion(&mut self.io, c);
                assert!(owned, "a completion that is nobody's: {c:?}");
            }
        }
    }

    /// Hand `c` to the client whose it is: whether it was one's.
    fn client_took(&mut self, c: Completion) -> bool {
        let io = &mut self.io;
        self.origins.iter_mut().any(|s3| s3.on_completion(io, c))
    }

    /// The next operation of the test that has ended, if one has, and
    /// the origin whose client it ended at: those that ended while the
    /// rig waited for its own first, then the clients' in the order of
    /// their origins. A test that polls a client itself misses the ones
    /// kept here.
    pub fn poll_from(&mut self) -> Option<(usize, Done)> {
        let kept = self.stash.pop_front();
        kept.or_else(|| {
            let mut clients = self.origins.iter_mut().enumerate();
            clients.find_map(|(at, s3)| s3.poll().map(|done| (at, done)))
        })
    }

    /// The same without the origin: all a test of one origin needs.
    pub fn poll(&mut self) -> Option<Done> {
        self.poll_from().map(|(_, done)| done)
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
            while let Some(done) = self.origins[0].poll() {
                if done.token() == token {
                    return done.outcome();
                }
                self.stash.push_back((0, done));
            }
            self.step();
        }
        panic!("the rig's own operation did not end in {STEPS} steps");
    }

    /// Store `body` at `key` at the server, through the first client, and
    /// step until it is there. The object's ETag, as an answer about it gives
    /// it: with its quotes.
    pub fn put(&mut self, key: &str, body: &[u8]) -> Vec<u8> {
        assert!(body.len() <= OBJECT_MOST as usize, "an object too large");
        let limit = Limit::new(ATTEMPTS, None);
        for _ in 0..TRIES {
            // Again each time: a fault may have flipped a bit of it.
            self.io.buf(TX)[..body.len()].copy_from_slice(body);
            let len = body.len() as u32;
            self.origins[0]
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

    /// Delete the object at `key` at the server, through the first
    /// client, and step until it is gone.
    pub fn erase(&mut self, key: &str) {
        for _ in 0..TRIES {
            self.origins[0]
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
