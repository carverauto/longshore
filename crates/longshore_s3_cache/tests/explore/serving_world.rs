// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the explorations of serving run on: a cache in front of the
//! in-tree origin, with its clients, on one simulated backend whose every
//! choice is the chooser's and whose zero-copy sends are watched
//! (`serving_io.rs`); and the driver's hands, which start a client or
//! make one hang up between any two ticks.
//!
//! The backend's shares, none overlapping:
//!
//! | whose        | sockets             | buffers                 | tokens from |
//! |--------------|---------------------|-------------------------|-------------|
//! | the clients  | `0..peers`          | small, two each         | `PEERS_AT`  |
//! | the origin   | `peers`, and `conns`| large, two a connection | `SERVER_AT` |
//! | the cache    | its plan's          | its plan's              | `CACHE_AT`  |
//! | its keys     | none                | one large               | `KEYS_AT`   |

use crate::peer::{At, End, Peer, PEER_TOKENS};
use crate::rig::{client, origin, ADDR, MS, ORIGIN_ADDR};
use crate::serving_io::Watched;
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::choose::{Chooser, Kind};
use longshore_common::sim::digest::{Digest, Digester};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::keys::{Keys, KeysConfig, KeysSizes};
use longshore_s3_cache::modes::{Modes, ModesSizes};
use longshore_s3_cache::store::{Path, StoreSizes, BLOCK_MIN};
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes, Origin};

pub const BLOCK: u32 = BLOCK_MIN;
/// The clients' buffers, and the cache's small ones.
const SMALL: u32 = 4096;
const PEERS_AT: u64 = 1 << 40;
const CACHE_AT: u64 = 2 << 40;
const SERVER_AT: u64 = 3 << 40;
const KEYS_AT: u64 = 4 << 40;
const HEARTBEAT: u64 = 1 << 50;
/// The region requests to the cache are signed for.
pub const REGION: &str = "us-test-1";
/// A peer's close, among its tokens.
const PEER_CLOSE: u64 = PEER_TOKENS - 1;

/// How a world is built.
#[derive(Clone, Copy)]
pub struct Plan {
    pub peers: u32,
    /// Memory chunks: the whole memory tier.
    pub chunks: u32,
    /// Pieces of an answer's body on their way at once.
    pub window: u32,
    pub fills: FillSizes,
    /// The largest object the origin holds, and how many it holds.
    pub object_most: u32,
    pub objects: u32,
    /// The cache's key file, if it verifies requests; if not, it trusts
    /// them all.
    pub keys: Option<&'static [u8]>,
    pub faults: Faults,
    /// The origin's connections, and the cache's store's to it: one
    /// where the fills ask one thing of it at a time.
    pub conns: u32,
    /// Calls the cache relays to the origin at once, past the fills'.
    pub relays: u32,
    /// The cache's mode file, if it has modes; if not, every key is
    /// kept under `immutable`.
    pub modes: Option<&'static str>,
}

/// One thing the driver does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Act {
    /// Client `i` connects and sends its request.
    Start(usize),
    /// Client `i` closes its connection, wherever it is.
    HangUp(usize),
}

/// The world of one run: the backend, the cache, the origin, the
/// clients, and the driver's books.
pub struct World {
    pub io: Watched,
    pub cache: Cache,
    pub server: Server,
    pub peers: Vec<Peer>,
    pub out: Completions,
    /// Completions that were nobody's.
    pub unowned: u32,
    /// The first disagreement of the cache's books.
    pub broken: Option<&'static str>,
    /// The simulator could go no further.
    pub stuck: bool,
}

/// The backend's limits before the cache's share, and the origin's
/// configuration on them.
fn base(plan: &Plan) -> (Limits, ServerConfig) {
    let (peers, conns) = (plan.peers, plan.conns);
    let limits = Limits::BASE
        .with_sockets_max(peers + 1 + conns)
        .with_buffers(2 * conns)
        .with_buffer_size(plan.object_most)
        .with_small_buffers(2 * peers)
        .with_small_buffer_size(SMALL)
        // A client's operation and close each; the origin's; the timer.
        .with_ops_max(2 * peers + conns + 1 + 1);
    let server = ServerConfig::builder(
        Sock::new(peers),
        conns,
        peers + 1,
        0,
        plan.object_most,
        SERVER_AT,
    )
    .head_max(SMALL)
    .objects_max(plan.objects)
    .checksum(|bytes: &[u8]| longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(bytes)))
    .build()
    .expect("the origin's configuration");
    (limits, server)
}

/// The cache planned on `before`, and its key table if the plan has
/// one: the limits with both shares.
fn plan_cache(plan: &Plan, before: Limits) -> (Limits, CacheConfig, Option<KeysConfig>) {
    let store = StoreSizes::new(plan.chunks, 4)
        .with_block(BLOCK)
        .with_key_max(16);
    let sizes = CacheSizes::new(plan.peers, store)
        .with_token_base(CACHE_AT)
        .with_fills(plan.fills)
        .with_origins(1, plan.conns, plan.fills.requests() + plan.relays)
        .with_window(plan.window);
    let (limits, config) = CacheConfig::plan(before, sizes).expect("the cache's plan");
    let Some(_) = plan.keys else {
        return (limits, config, None);
    };
    // Reread far past any run: the table is the one loaded at build.
    let key_sizes = KeysSizes::new(4, 8)
        .with_token_base(KEYS_AT)
        .with_reread_ns(3_600_000 * MS)
        .with_file_max(SMALL);
    let (limits, keys) = KeysConfig::plan(limits, key_sizes).expect("the keys' plan");
    (limits, config, Some(keys))
}

impl World {
    /// The world `plan` describes, every decision asked of `chooser`.
    pub fn new(plan: &Plan, chooser: Chooser) -> World {
        let (before, server_config) = base(plan);
        let (limits, config, keys_config) = plan_cache(plan, before);
        let sim = SimIo::with_chooser(limits, 1, plan.faults, chooser);
        let mut io = Watched::new(sim);
        let mut server = Server::new(server_config);
        let started = server.start(&mut io, ORIGIN_ADDR).expect("the origin");
        assert_eq!(started, ORIGIN_ADDR);
        let mut s3 = origin((&limits, &config), 0, client, ORIGIN_ADDR);
        s3.start(&mut io);
        let origins = vec![Origin::new("bucket", s3)];
        let cache = Cache::new(config, &limits, origins).expect("the cache");
        let mut cache = match (plan.keys, keys_config) {
            (Some(text), Some(keys_config)) => {
                let file = io.register_file("/etc/cache/keys").expect("a key file");
                io.sim.set_file(file, Some(text));
                let mut keys = Keys::new(keys_config, &limits, REGION, file);
                keys.load(text).expect("a key file that reads");
                cache.with_keys(keys)
            }
            _ => cache.trusting(),
        };
        if let Some(text) = plan.modes {
            let mut modes = Modes::new(ModesSizes::new(4));
            modes.load(text.as_bytes()).expect("a mode file that reads");
            cache = cache.with_modes(modes);
        }
        assert_eq!(
            cache.listen(&mut io, ADDR).expect("the cache listens"),
            ADDR
        );
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .expect("the timer");
        let peer = |i: u32| {
            let bufs = (limits.small(2 * i), limits.small(2 * i + 1));
            Peer::new(Sock::new(i), bufs, PEERS_AT + u64::from(i) * PEER_TOKENS)
        };
        World {
            io,
            cache,
            server,
            peers: (0..plan.peers).map(peer).collect(),
            out: Completions::new(64),
            unowned: 0,
            broken: None,
            stuck: false,
        }
    }

    /// Store `body` at `key` at the origin: its ETag, quotes and all.
    pub fn put(&mut self, key: &str, body: &[u8]) -> String {
        let etag = self.server.store_object(&format!("/{key}"), body);
        String::from_utf8(etag.expect("stored").to_vec()).expect("an ETag")
    }

    /// Put blocks `blocks` of `body`, the object `key` at the origin at
    /// `etag`, in the cache's memory tier, as if they had been fetched.
    pub fn warm(&mut self, key: &str, (body, etag): (&[u8], &str), blocks: &[u32]) {
        let (store, x) = self.cache.store_mut();
        let path = Path::new(0, key.as_bytes());
        let object = (etag.as_bytes(), body.len() as u64);
        let version = store.learn(x, path, object, 0).expect("learned");
        // Described as the origin describes it, as a HEAD would have.
        let lines: [(&[u8], &[u8]); 1] = [(b"Last-Modified", b"Wed, 21 Oct 2015 07:28:00 GMT")];
        assert!(store.describe(path, version, lines));
        for &n in blocks {
            let from = (n * BLOCK) as usize;
            let bytes = &body[from..body.len().min(from + BLOCK as usize)];
            let chunk = store.take(x).expect("a chunk");
            self.io.buf(chunk.buf())[..bytes.len()].copy_from_slice(bytes);
            store.insert(x, path, (version, n), chunk).expect("kept");
            let _: bool = store.release(x, chunk);
        }
    }

    /// Client `i` connects, sends `request`, and reads until it has
    /// `expect` bytes or the cache ends the connection.
    pub fn start(&mut self, i: usize, request: &[u8], expect: usize) {
        self.peers[i].start(&mut self.io, ADDR, request, expect as u32);
    }

    /// Client `i` closes its connection, wherever it is: what it has in
    /// flight ends with the close.
    pub fn hang_up(&mut self, i: usize) {
        let p = &mut self.peers[i];
        match p.at {
            At::Connecting | At::Sending { .. } | At::Receiving | At::Stalled => {
                (p.end, p.at) = (Some(End::Failed(0)), At::Closing);
                let close = Op::Close { sock: p.sock };
                let token = Token::new(p.token_base + PEER_CLOSE);
                self.io.submit(token, close).expect("room for a close");
            }
            At::Idle | At::Closing | At::Done => {}
        }
    }

    /// The driver's next act among `open` that may come now, or `None`
    /// for a tick: the chooser's to say while anything is in flight; an
    /// act when nothing is.
    pub fn choose(&mut self, open: usize) -> Option<usize> {
        if open == 0 {
            return None;
        }
        let quiet = self.quiet();
        let chooser = self.io.sim.chooser_mut();
        if quiet {
            return Some(chooser.below(Kind::Act, open as u64) as usize);
        }
        (chooser.below(Kind::Act, open as u64 + 1) as usize).checked_sub(1)
    }

    /// Whether nothing of the clients is in flight: every one started is
    /// done, and the cache owes nothing and has no connection open.
    pub fn quiet(&self) -> bool {
        let idle = |p: &Peer| p.at == At::Idle || p.done();
        self.peers.iter().all(idle) && self.settled()
    }

    /// Whether the cache owes nothing, holds no connection, waits for no
    /// fetch, and no zero-copy send is in flight.
    pub fn settled(&self) -> bool {
        self.cache.at_rest()
            && self.cache.open() == 0
            && self.cache.fills().at_rest()
            && self.io.sends() == 0
    }

    /// One tick, its completions handed out, the cache polled; the books
    /// checked, and the zero-copy sends, after each. `false` when the
    /// simulator can go no further.
    pub fn tick(&mut self) -> bool {
        if self.io.tick(true, &mut self.out).is_err() {
            self.stuck = true;
            return false;
        }
        self.io.check();
        while let Some(c) = self.out.pop() {
            self.io.completed(c);
            if c.token().get() == HEARTBEAT {
                let beat = Op::Timeout { nanos: 10 * MS };
                self.stuck |= self.io.submit(Token::new(HEARTBEAT), beat).is_err();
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
        true
    }

    fn check(&mut self) {
        self.io.check();
        if let Err(broken) = self.cache.audit() {
            self.broken = self.broken.or(Some(broken.what()));
        }
    }

    /// What client `i` received.
    pub fn received(&self, i: usize) -> &[u8] {
        let p = &self.peers[i];
        &self.io.sim.peek(p.rx)[..p.have as usize]
    }

    /// Whether every chunk is free once the store has forgotten `keys`:
    /// nobody but the store held one at the end.
    pub fn let_go(&mut self, keys: &[&str]) -> bool {
        let (store, x) = self.cache.store_mut();
        for key in keys {
            let _: bool = store.forget(x, Path::new(0, key.as_bytes()));
        }
        let memory = store.config().memory() as usize;
        self.cache.extents().free_count() == memory
    }

    /// All of the world that can change what a run does next.
    pub fn digest(&self, d: &mut Digester) {
        let mut dead: Vec<BufId> = self.cache.dead_buffers().collect();
        dead.extend(self.server.dead_buffers());
        dead.extend(self.peers.iter().filter_map(Peer::dead_buffer));
        self.io.sim.digest_except(&dead, d);
        self.cache.digest(d);
        // Of the cache's buffers, only the bytes it will read again.
        for (buf, from, to) in self.cache.live_spans() {
            d.add(&(buf, from, to));
            d.add_contents(&self.io.sim.peek(buf)[from as usize..to as usize]);
        }
        self.server.digest(d);
        self.io.digest(d);
        self.out.digest(d);
        d.add(&self.peers);
        d.add(&(self.unowned, self.broken, self.stuck));
    }
}
