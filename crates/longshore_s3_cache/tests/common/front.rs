// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache in front of an origin, with its clients, on one simulated
//! backend: the in-tree server is the origin, and the cache's own S3
//! store fetches from it. What the origin holds a test puts there
//! directly ([`Front::put`]), so its ETags, ranges and checksums are the
//! server's own. Every step is one tick with its completions handed out
//! and the cache polled; the cache's books are checked after every
//! completion and every poll.
//!
//! The backend's shares, none overlapping:
//!
//! | whose        | sockets                  | buffers                     | tokens from |
//! |--------------|--------------------------|-----------------------------|-------------|
//! | the clients  | `0..peers`               | large, two each             | `PEERS_AT`  |
//! | the origin   | `peers`, and `CONNS`     | large, two a connection     | `SERVER_AT` |
//! | the cache    | its plan's, then its origin's | small; chunks; heads   | `CACHE_AT`  |

use super::peer::{At, Peer, PEER_TOKENS};
use super::rig::{client, origin, ADDR, MS, ORIGIN_ADDR};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::{DiskConfig, Faults, SimIo};
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::keys::{Keys, KeysConfig, KeysSizes};
use longshore_s3_cache::modes::{Modes, ModesSizes, NEVER};
use longshore_s3_cache::store::{DiskFiles, Path, StoreEvent};
use longshore_s3_cache::store::{StoreSizes, BLOCK_MIN};
use longshore_s3_cache::Event;
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes, Origin};

/// The store's block.
pub const BLOCK: u32 = BLOCK_MIN;
/// The largest object the origin holds, and what a client reads at most.
pub const OBJECT_MOST: u32 = 4 * BLOCK;
/// A client's buffers: an object and an answer's head.
pub const LARGE: u32 = OBJECT_MOST + 4096;
/// The origin's connections, and the cache's store's to it.
pub const CONNS: u32 = 4;
pub const SMALL: u32 = 4096;
const PEERS_AT: u64 = 1 << 40;
const CACHE_AT: u64 = 2 << 40;
const SERVER_AT: u64 = 3 << 40;
const KEYS_AT: u64 = 4 << 40;
const HEARTBEAT: u64 = 1 << 50;
/// The region requests to the cache are signed for.
pub const REGION: &str = "us-test-1";
/// Calls the cache relays to the origin at once.
pub const RELAYS: u32 = 4;

/// How a front is built.
#[derive(Clone, Copy)]
pub struct Plan {
    pub peers: u32,
    pub conns: u32,
    pub store: StoreSizes,
    pub fills: FillSizes,
    pub window: u32,
    pub head_ns: u64,
    pub answer_ns: u64,
    pub seed: u64,
    pub faults: Faults,
    /// The cache's key file, if it verifies requests; if not, it trusts
    /// them all.
    pub keys: Option<&'static [u8]>,
    /// Uploads whose parts the cache keeps, and parts of each.
    pub uploads: (u32, u32),
    /// How long an upload may go without a part or its end.
    pub upload_ns: u64,
    /// The cache's mode file, if it has modes; if not, every key is
    /// kept under `immutable`.
    pub modes: Option<&'static str>,
    /// Chunks a body of more than a block holds while it is relayed.
    pub stream_chunks: u16,
    /// The cache is a shard of a cluster.
    pub shards: bool,
}

impl Plan {
    /// The cache's counts this plan gives.
    fn sizes(&self) -> CacheSizes {
        CacheSizes::new(self.conns, self.store)
            .with_token_base(CACHE_AT)
            .with_fills(self.fills)
            .with_origins(1, CONNS, self.fills.requests() + RELAYS)
            .with_uploads(self.uploads.0, self.uploads.1)
            .with_upload_ns(self.upload_ns)
            .with_window(self.window)
            .with_stream_chunks(u32::from(self.stream_chunks))
            .with_shards(self.shards)
            .with_head_ns(self.head_ns)
            .with_answer_ns(self.answer_ns)
    }

    /// `peers` clients, as many connections, a store of `chunks` chunks
    /// in memory, fills of four at once and room for all to wait.
    pub fn new(peers: u32, chunks: u32) -> Plan {
        Plan {
            peers,
            conns: peers,
            store: StoreSizes::new(chunks, 16).with_block(BLOCK),
            fills: FillSizes::new(4, 64).with_room(64),
            window: 4,
            head_ns: 2_000 * MS,
            answer_ns: 2_000 * MS,
            seed: 1,
            faults: Faults::NONE,
            keys: None,
            uploads: (2, 4),
            upload_ns: 5_000 * MS,
            modes: None,
            stream_chunks: 4,
            shards: false,
        }
    }
}

pub struct Front {
    pub io: SimIo,
    pub cache: Cache,
    pub server: Server,
    pub peers: Vec<Peer>,
    pub out: Completions,
    pub limits: Limits,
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
        .with_buffers(2 * peers + 2 * CONNS)
        .with_buffer_size(LARGE)
        .with_small_buffer_size(SMALL)
        // A client's operation and close each; the origin's; the timer.
        .with_ops_max(2 * peers + CONNS + 1 + 1);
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
    .build()
    .expect("the origin's configuration");
    (limits, server)
}

impl Front {
    pub fn new(plan: Plan) -> Front {
        let (before, server_config) = base(plan.peers);
        let sizes = plan.sizes();
        let (limits, config) = CacheConfig::plan(before, sizes).expect("the front's plan");
        let key_sizes = KeysSizes::new(4, 8)
            .with_token_base(KEYS_AT)
            .with_reread_ns(1_000 * MS)
            .with_file_max(4096);
        let (limits, keys_config) = match plan.keys {
            Some(_) => {
                let (planned, keys) = KeysConfig::plan(limits, key_sizes).expect("the keys' plan");
                (planned, Some(keys))
            }
            None => (limits, None),
        };
        let mut io = SimIo::new(limits, plan.seed, plan.faults);
        io.setup_disk(
            DiskConfig::BASE
                .with_max_files(4)
                .with_max_dirs(2)
                .with_max_bytes_per_file(4 << 20)
                .with_max_name_len(64)
                .with_sector_size(4096),
        );
        let mut server = Server::new(server_config);
        assert_eq!(server.start(&mut io, ORIGIN_ADDR).unwrap(), ORIGIN_ADDR);
        let mut s3 = origin((&limits, &config), 0, client, ORIGIN_ADDR);
        s3.start(&mut io);
        let origins = vec![Origin::new("bucket", s3)];
        let cache = Cache::new(config, &limits, origins).unwrap();
        // Its clients sign nothing, unless the plan has a key table.
        let cache = match (plan.keys, keys_config) {
            (Some(text), Some(keys_config)) => {
                let file = io.register_file("/etc/cache/keys").expect("a key file");
                io.set_file(file, Some(text));
                let mut keys = Keys::new(keys_config, &limits, REGION, file);
                keys.load(text).expect("a key file that reads");
                cache.with_keys(keys)
            }
            _ => cache.trusting(),
        };
        let mut cache = moded(cache, plan.modes);
        assert_eq!(cache.listen(&mut io, ADDR).unwrap(), ADDR);
        if config.store().disk() > 0 {
            cache
                .open_disk(&mut io, &DiskFiles::new(&["tier.cache"]))
                .expect("the disk tier opens");
        }
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .expect("the rig's timer");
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
            limits,
            unowned: 0,
            broken: None,
        }
    }

    /// Step until the disk tier is ready.
    pub fn disk_ready(&mut self) {
        for _ in 0..1_000 {
            self.step();
            if let Some(event) = self.cache.next_event() {
                assert_eq!(event, Event::Store(StoreEvent::DiskReady));
                return;
            }
        }
        panic!("the disk tier did not come to be ready");
    }

    /// Store `body` at `key` at the origin: its ETag, quotes and all.
    pub fn put(&mut self, key: &str, body: &[u8]) -> String {
        let target = format!("/{key}");
        let etag = self.server.store_object(&target, body).expect("stored");
        String::from_utf8(etag.to_vec()).unwrap()
    }

    /// Start client `i`: send `request`, wait for `expect` bytes.
    pub fn start(&mut self, i: usize, request: &[u8], expect: usize) {
        self.peers[i].start(&mut self.io, ADDR, request, expect as u32);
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
                    .peers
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

    /// Step until every client is done and the cache owes nothing, or
    /// fail after `steps`.
    pub fn run(&mut self, steps: u32) {
        for _ in 0..steps {
            let done = |p: &Peer| p.done() || p.at == At::Idle;
            if self.peers.iter().all(done) && self.cache.at_rest() {
                return;
            }
            self.step();
            assert_eq!(self.broken, None, "the cache's books disagree");
            assert_eq!(self.unowned, 0, "a completion nobody's");
        }
        panic!("not settled after {steps} steps: {:?}", self.peers);
    }

    /// Step `steps` times.
    pub fn steps(&mut self, steps: u32) {
        for _ in 0..steps {
            self.step();
            assert_eq!(self.broken, None, "the cache's books disagree");
        }
    }

    /// What client `i` received.
    pub fn received(&mut self, i: usize) -> Vec<u8> {
        self.peers[i].received(&mut self.io).to_vec()
    }

    /// Step until `ns` more of the backend's time have passed.
    pub fn wait(&mut self, ns: u64) {
        let until = self.io.now_ns() + ns;
        while self.io.now_ns() < until {
            self.step();
            assert_eq!(self.broken, None, "the cache's books disagree");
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

/// `cache`, with the modes of `file` if it is given one.
fn moded(cache: Cache, file: Option<&str>) -> Cache {
    let Some(text) = file else {
        return cache;
    };
    let mut modes = Modes::new(ModesSizes::new(8));
    modes.load(text.as_bytes()).expect("a mode file that reads");
    cache.with_modes(modes)
}

impl Front {
    /// Store `bytes` at `key` at the origin, and make the cache's store
    /// know it as a store restored from an earlier run does: its block 0
    /// in memory, confirmed at never.
    pub fn restored(&mut self, key: &str, bytes: &[u8]) {
        let etag = self.put(key, bytes);
        let path = Path::new(0, key.as_bytes());
        let (store, x) = self.cache.store_mut();
        let fact = (etag.as_bytes(), bytes.len() as u64);
        let version = store.learn(x, path, fact, NEVER).expect("learned");
        let chunk = store.take(x).expect("a chunk");
        self.io.buf(chunk.buf())[..bytes.len()].copy_from_slice(bytes);
        let (kept, holds) = self.cache.store_mut();
        kept.insert(holds, path, (version, 0), chunk)
            .expect("entered");
        let _: bool = kept.release(holds, chunk);
    }
}

/// `len` bytes that `seed` and each byte's place decide.
pub fn body(seed: u8, len: usize) -> Vec<u8> {
    let byte = |at: usize| {
        let mixed = (at as u64 ^ (u64::from(seed) << 56)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (mixed >> 56) as u8
    };
    (0..len).map(byte).collect()
}

/// A GET of `key` of the bucket with `more` header lines.
pub fn get(key: &str, more: &str) -> Vec<u8> {
    format!("GET /bucket/{key} HTTP/1.1\r\nHost: cache.test\r\n{more}\r\n").into_bytes()
}

/// A HEAD of `key` of the bucket with `more` header lines.
pub fn head(key: &str, more: &str) -> Vec<u8> {
    format!("HEAD /bucket/{key} HTTP/1.1\r\nHost: cache.test\r\n{more}\r\n").into_bytes()
}

/// A call of `method` on `target` of the bucket (its key and query) with
/// `more` header lines and `body`, its length declared.
pub fn call(method: &str, target: &str, more: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "{method} /bucket/{target} HTTP/1.1\r\nHost: cache.test\r\nContent-Length: {}\r\n{more}\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

/// The head and body of an answer read off the wire: the head as text.
pub fn split(answer: &[u8]) -> (String, &[u8]) {
    let end = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a whole head")
        + 4;
    (
        String::from_utf8(answer[..end].to_vec()).unwrap(),
        &answer[end..],
    )
}
