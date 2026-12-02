// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! A cache on the simulator, in front of the in-tree origin, served by
//! two clients that do what the fuzzer says: connect, send pieces of
//! requests or bytes of its own, pipelined or cut anywhere, read or stop
//! reading, shut their side, hang up, connect again, while the backend
//! ticks. Never a panic; the cache's books agree after every completion
//! and every poll; what a client reads starts as an HTTP answer; and once
//! the clients are gone, every connection is closed, nothing waits, and
//! every chunk is free when the store forgets what it learned.
//!
//! The input is read two bytes at a time, an act and its argument.

use libfuzzer_sys::fuzz_target;
use longshore_common::io::{BufId, Completion, Completions, Io, Limits, Op, Shut, Sock, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::client::ClientConfig;
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::store::{Path, StoreSizes, BLOCK_MIN};
use longshore_s3_cache::{Cache, CacheConfig, CacheSizes, Origin};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

const MS: u64 = 1_000_000;
const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 9)), 9000);
const ORIGIN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);
const CLIENTS: u32 = 2;
const CONNS: u32 = 1;
const SMALL: u32 = 4096;
const BLOCK: u32 = BLOCK_MIN;
/// Object `b`: a block and a hundred bytes, so that a read may need two
/// pieces and a fetch.
const BIG: usize = BLOCK as usize + 100;
const CLIENTS_AT: u64 = 1 << 40;
const CACHE_AT: u64 = 2 << 40;
const SERVER_AT: u64 = 3 << 40;
const HEARTBEAT: u64 = 1 << 50;
const KEYS: [&str; 3] = ["a", "b", "missing"];
/// Ticks a run is given to end once its clients are gone.
const WIND_DOWN: u32 = 50_000;

/// Pieces a client may send: whole requests, parts of one, and calls the
/// cache refuses.
const PIECES: [&[u8]; 16] = [
    b"GET /bucket/a HTTP/1.1\r\nHost: c\r\n\r\n",
    b"GET /bucket/b HTTP/1.1\r\nHost: c\r\n\r\n",
    b"GET /bucket/b HTTP/1.1\r\nHost: c\r\nRange: bytes=65530-65545\r\n\r\n",
    b"GET /bucket/missing HTTP/1.1\r\nHost: c\r\n\r\n",
    b"HEAD /bucket/a HTTP/1.1\r\nHost: c\r\n\r\n",
    b"GET /bucket/a HTTP/1.1\r\n",
    b"GET /bucket/b HTTP/1.1\r\n",
    b"Host: c\r\n",
    b"Range: bytes=0-9\r\n",
    b"Range: bytes=65000-\r\n",
    b"Connection: close\r\n",
    b"If-None-Match: \"x\"\r\n",
    b"\r\n",
    b"PUT /bucket/a HTTP/1.1\r\nHost: c\r\nContent-Length: 5\r\n\r\nhello",
    b"GET /other/a HTTP/1.1\r\nHost: c\r\n\r\n",
    b"DELETE /bucket/b HTTP/1.1\r\nHost: c\r\n\r\n",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum At {
    Idle,
    Connecting,
    Open,
    Closing,
}

/// A client that does what it is told, one send and one receive at a
/// time at most.
struct Client {
    sock: Sock,
    tx: BufId,
    rx: BufId,
    token: u64,
    at: At,
    sending: bool,
    receiving: bool,
    /// Bytes read on this connection.
    got: u32,
}

const K_CONNECT: u64 = 0;
const K_SEND: u64 = 1;
const K_RECV: u64 = 2;
const K_CLOSE: u64 = 3;
const K_SHUT: u64 = 4;
const TOKENS: u64 = 5;

impl Client {
    fn submit(&self, io: &mut SimIo, kind: u64, op: Op) -> bool {
        io.submit(Token::new(self.token + kind), op).is_ok()
    }

    /// Connect, once the last connection's operations have all ended.
    fn connect(&mut self, io: &mut SimIo) {
        let op = Op::Connect {
            sock: self.sock,
            addr: ADDR,
        };
        let ended = self.at == At::Idle && !self.sending && !self.receiving;
        if ended && self.submit(io, K_CONNECT, op) {
            (self.at, self.got) = (At::Connecting, 0);
        }
    }

    fn send(&mut self, io: &mut SimIo, bytes: &[u8]) {
        if self.at != At::Open || self.sending || bytes.is_empty() {
            return;
        }
        let len = bytes.len().min(SMALL as usize);
        io.buf(self.tx)[..len].copy_from_slice(&bytes[..len]);
        let op = Op::Send {
            sock: self.sock,
            buf: self.tx,
            off: 0,
            len: len as u32,
            zero_copy: false,
        };
        self.sending = self.submit(io, K_SEND, op);
    }

    fn recv(&mut self, io: &mut SimIo, len: u32) {
        if self.at != At::Open || self.receiving {
            return;
        }
        // Read on where the last read stopped, from the start once full.
        let off = self.got % SMALL;
        let len = len.clamp(1, SMALL - off);
        let op = Op::Recv {
            sock: self.sock,
            buf: self.rx,
            off,
            len,
        };
        self.receiving = self.submit(io, K_RECV, op);
    }

    fn shut(&mut self, io: &mut SimIo) {
        if self.at == At::Open {
            let how = Shut::Write;
            let _: bool = self.submit(
                io,
                K_SHUT,
                Op::Shutdown {
                    sock: self.sock,
                    how,
                },
            );
        }
    }

    fn close(&mut self, io: &mut SimIo) {
        if matches!(self.at, At::Connecting | At::Open)
            && self.submit(io, K_CLOSE, Op::Close { sock: self.sock })
        {
            self.at = At::Closing;
        }
    }

    /// Feed `c`; `false` if it is not this client's.
    fn on_completion(&mut self, io: &SimIo, c: Completion) -> bool {
        let Some(kind) = c
            .token()
            .get()
            .checked_sub(self.token)
            .filter(|k| *k < TOKENS)
        else {
            return false;
        };
        let result = c.result();
        match kind {
            K_CONNECT if self.at == At::Connecting => {
                self.at = if result < 0 { At::Idle } else { At::Open };
            }
            K_SEND => self.sending = false,
            K_RECV => {
                self.receiving = false;
                let n = u32::try_from(result).unwrap_or(0);
                // What a client reads first is the start of an answer.
                let from = self.got % SMALL;
                let seen = &io.peek(self.rx)[from as usize..(from + n) as usize];
                let answer = b"HTTP/1.1 ";
                if self.got < answer.len() as u32 {
                    let at = self.got as usize;
                    let upto = (at + seen.len()).min(answer.len());
                    assert_eq!(&seen[..upto - at], &answer[at..upto], "not an answer");
                }
                self.got += n;
            }
            K_CLOSE => self.at = At::Idle,
            _ => {}
        }
        true
    }
}

/// The bytes of object `k`.
fn object(k: usize) -> Vec<u8> {
    let len = if k == 1 { BIG } else { 100 };
    (0..len)
        .map(|at| (at as u8).wrapping_mul(31) ^ k as u8)
        .collect()
}

/// The origin's store, as the cache plans it.
fn s3(limits: &Limits, config: &CacheConfig) -> S3 {
    let http = config
        .origin_client(limits, 0)
        .expect("an origin planned")
        .max_age_ns(60_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(1_000 * MS)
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

struct World {
    io: SimIo,
    cache: Cache,
    server: Server,
    clients: Vec<Client>,
    out: Completions,
}

impl World {
    fn new() -> World {
        let limits = Limits::BASE
            .with_sockets_max(CLIENTS + 1 + CONNS)
            .with_buffers(2 * CONNS)
            .with_buffer_size(BIG as u32)
            .with_small_buffers(2 * CLIENTS)
            .with_small_buffer_size(SMALL)
            .with_ops_max(3 * CLIENTS + CONNS + 1 + 1);
        let server_config = ServerConfig::builder(
            Sock::new(CLIENTS),
            CONNS,
            CLIENTS + 1,
            0,
            BIG as u32,
            SERVER_AT,
        )
        .head_max(SMALL)
        .objects_max(2)
        .build()
        .expect("the origin's configuration");
        let store = StoreSizes::new(3, 8).with_block(BLOCK).with_key_max(16);
        let fills = FillSizes::new(1, 8).with_room(1);
        let sizes = CacheSizes::new(CLIENTS, store)
            .with_token_base(CACHE_AT)
            .with_fills(fills)
            .with_origins(1, CONNS, fills.requests())
            .with_window(2)
            .with_head_ns(50 * MS)
            .with_answer_ns(50 * MS);
        let (limits, config) = CacheConfig::plan(limits, sizes).expect("the plan");
        let mut io = SimIo::new(limits, 1, Faults::NONE);
        let mut server = Server::new(server_config);
        let _: SocketAddr = server.start(&mut io, ORIGIN).expect("the origin listens");
        let mut origin = s3(&limits, &config);
        origin.start(&mut io);
        let cache = Cache::new(config, &limits, vec![Origin::new("bucket", origin)]);
        let mut cache = cache.expect("the cache").trusting();
        let _: SocketAddr = cache.listen(&mut io, ADDR).expect("the cache listens");
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .expect("the timer");
        let mut w = World {
            io,
            cache,
            server,
            clients: (0..CLIENTS)
                .map(|i| Client {
                    sock: Sock::new(i),
                    tx: limits.small(2 * i),
                    rx: limits.small(2 * i + 1),
                    token: CLIENTS_AT + u64::from(i) * TOKENS,
                    at: At::Idle,
                    sending: false,
                    receiving: false,
                    got: 0,
                })
                .collect(),
            out: Completions::new(64),
        };
        w.stock();
        w
    }

    /// The origin holds `a` and `b`; the cache holds `a`.
    fn stock(&mut self) {
        let etag = self
            .server
            .store_object("/a", &object(0))
            .expect("stored")
            .to_vec();
        let _: &[u8] = self.server.store_object("/b", &object(1)).expect("stored");
        let bytes = object(0);
        let (store, x) = self.cache.store_mut();
        let path = Path::new(0, b"a");
        let version = store
            .learn(x, path, (&etag, bytes.len() as u64), 0)
            .expect("learned");
        let chunk = store.take(x).expect("a chunk");
        self.io.buf(chunk.buf())[..bytes.len()].copy_from_slice(&bytes);
        store.insert(x, path, (version, 0), chunk).expect("kept");
        let _: bool = store.release(x, chunk);
    }

    /// One tick, its completions handed out, the cache polled; the books
    /// checked after each.
    fn tick(&mut self) {
        self.io
            .tick(true, &mut self.out)
            .expect("the simulator goes on");
        while let Some(c) = self.out.pop() {
            if c.token().get() == HEARTBEAT {
                let beat = Op::Timeout { nanos: 10 * MS };
                self.io
                    .submit(Token::new(HEARTBEAT), beat)
                    .expect("the timer");
            } else if !self.cache.on_completion(&mut self.io, c)
                && !self
                    .clients
                    .iter_mut()
                    .any(|p| p.on_completion(&self.io, c))
            {
                assert!(
                    self.server.on_completion(&mut self.io, c),
                    "a completion nobody's"
                );
            }
            assert_eq!(self.cache.audit().map_err(|b| b.what()), Ok(()));
        }
        let now = self.io.now_ns();
        self.cache.poll(&mut self.io, now);
        assert_eq!(self.cache.audit().map_err(|b| b.what()), Ok(()));
    }

    /// Act `act` with `arg`, and the input that follows for raw bytes.
    fn act(&mut self, (act, arg): (u8, u8), rest: &mut &[u8]) {
        let c = &mut self.clients[usize::from(arg & 1)];
        let io = &mut self.io;
        match act % 8 {
            0 => c.connect(io),
            1 => c.send(io, PIECES[usize::from(arg >> 1) % PIECES.len()]),
            2 => {
                let (raw, more) = rest.split_at(usize::from(arg >> 1).min(rest.len()));
                c.send(io, raw);
                *rest = more;
            }
            3 => c.recv(io, u32::from(arg >> 1) * 16 + 1),
            4 => c.close(io),
            5 => c.shut(io),
            _ => {
                for _ in 0..=arg % 16 {
                    self.tick();
                }
            }
        }
    }

    /// The clients hang up; the cache is given time to end everything.
    /// Then nothing is left: no connection, nothing waiting, and every
    /// chunk free once the store forgets what it learned.
    fn wind_down(&mut self) {
        for _ in 0..WIND_DOWN {
            for c in &mut self.clients {
                c.close(&mut self.io);
            }
            let gone = self
                .clients
                .iter()
                .all(|c| c.at == At::Idle && !c.sending && !c.receiving);
            if gone
                && self.cache.open() == 0
                && self.cache.at_rest()
                && self.cache.fills().at_rest()
            {
                break;
            }
            self.tick();
        }
        assert_eq!(self.cache.open(), 0, "a connection left open");
        assert!(
            self.cache.at_rest() && self.cache.fills().at_rest(),
            "something left waiting"
        );
        let (store, x) = self.cache.store_mut();
        for key in KEYS {
            let _: bool = store.forget(x, Path::new(0, key.as_bytes()));
        }
        let memory = self.cache.store().config().memory() as usize;
        assert_eq!(
            self.cache.extents().free_count(),
            memory,
            "a chunk still held"
        );
    }
}

fuzz_target!(|data: &[u8]| {
    let mut w = World::new();
    let mut rest = data;
    while let [act, arg, more @ ..] = rest {
        rest = more;
        w.act((*act, *arg), &mut rest);
    }
    w.wind_down();
});
