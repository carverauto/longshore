// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Shared by the test files in this directory: the simulated world and its helpers.
#![expect(
    dead_code,
    reason = "shared by the test binaries in this directory; each binary uses only part of it"
)]

pub use longshore_common::io::alloc_guard::{sealed, Guard};
pub use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
pub use longshore_common::sim::{Faults, SimIo};
pub use longshore_http_client::client::{self, Client, Done, Error, Handled, Request, Response};
pub use longshore_http_client::server::{self, Server};
pub use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// Hand-driven peers that share no parsing code with the client.
pub mod raw;

#[global_allocator]
static ALLOC: Guard = Guard;

pub const CONNS: u32 = 3;

pub const BUF: u32 = 32 * 1024;

pub const HEAD_MAX: u32 = 2048;

pub const MS: u64 = 1_000_000;

pub const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);

pub const HEARTBEAT: u64 = 1 << 50;

// Buffers: client heads 0..3, server (head, body) pairs 3..9, then user buffers.
pub const TX: BufId = BufId::new(9);

pub const RX: BufId = BufId::new(10);

// Two more sockets and one more op for a hand-driven peer.
pub const LIMITS: Limits = Limits::BASE
    .with_sockets_max(1 + CONNS * 2 + 2)
    .with_buffers(11)
    .with_buffer_size(BUF)
    .with_ops_max(CONNS * 2 + CONNS + 1 + 1 + 1);

pub struct World {
    pub io: SimIo,
    pub client: Client,
    pub server: Server,
    pub out: Completions,
    pub done: Vec<Done>,
}

/// The test client's configuration, for a test to change before building it.
pub fn client_builder() -> client::ClientConfigBuilder {
    client_builder_with(CONNS, BUF)
}

/// As [`client_builder`], with another number of connections or buffer size.
pub fn client_builder_with(connections_max: u32, buffer_size: u32) -> client::ClientConfigBuilder {
    client::ClientConfig::builder(connections_max, 1, 0, buffer_size, 1 << 40)
        .head_max(HEAD_MAX)
        .max_age_ns(10_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(2_000 * MS)
        .zero_copy_min(4096)
        .tls_batch(256 * 1024)
}

pub fn client_cfg() -> client::ClientConfig {
    client_builder().build().unwrap()
}

pub fn world_with(seed: u64, faults: Faults, cfg: client::ClientConfig) -> World {
    let mut io = SimIo::new(LIMITS, seed, faults);
    let mut server = Server::new(
        server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, CONNS, BUF, 2 << 40)
            .head_max(HEAD_MAX)
            .objects_max(4)
            .build()
            .unwrap(),
    );
    let _: SocketAddr = server.start(&mut io, ADDR).unwrap();
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
        .unwrap();
    World {
        io,
        client: Client::new(cfg),
        server,
        out: Completions::new(16),
        done: Vec::with_capacity(64),
    }
}

pub fn world(seed: u64, faults: Faults) -> World {
    world_with(seed, faults, client_cfg())
}

impl World {
    /// Run until `n` requests have finished in total. The owner's heartbeat
    /// drives client timeouts, as a real event loop would.
    pub fn run_until_done(&mut self, n: usize) {
        let World {
            io,
            client,
            server,
            out,
            done,
        } = self;
        sealed(|| {
            while done.len() < n {
                io.tick(true, out).expect("simulation deadlock");
                while let Some(c) = out.pop() {
                    if c.token().get() == HEARTBEAT {
                        client.tick(io);
                        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                            .unwrap();
                        continue;
                    }
                    match client.on_completion(io, c) {
                        Handled::Done(d) => done.push(d),
                        Handled::Pending => {}
                        Handled::NotMine => {
                            assert!(server.on_completion(io, c), "unrouted completion {c:?}")
                        }
                    }
                }
            }
        })
    }

    /// Let both sides settle (closes, keep-alive bookkeeping) for `ms` of virtual time.
    pub fn settle(&mut self, ms: u64) {
        let until = self.io.now_ns() + ms * MS;
        let World {
            io,
            client,
            server,
            out,
            done,
        } = self;
        sealed(|| {
            while io.now_ns() < until {
                io.tick(true, out).expect("simulation deadlock");
                while let Some(c) = out.pop() {
                    if c.token().get() == HEARTBEAT {
                        client.tick(io);
                        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                            .unwrap();
                    } else if let Handled::Done(d) = match client.on_completion(io, c) {
                        Handled::NotMine => {
                            let _: bool = server.on_completion(io, c);
                            Handled::Pending
                        }
                        h @ (Handled::Pending | Handled::Done(_)) => h,
                    } {
                        done.push(d);
                    }
                }
            }
        })
    }

    pub fn start(
        &mut self,
        token: u64,
        method: &str,
        target: &str,
        body: Option<u32>,
    ) -> Result<(), Error> {
        let req = Request::new(method, target, "objects.test", 0, ADDR)
            .with_headers(&[("x-test", b"1")])
            .with_body(body.map(|n| (TX, n)))
            .with_response_buf(Some(RX));
        self.client.start(&mut self.io, token, &req)
    }

    /// One request, start to finish.
    pub fn request(
        &mut self,
        method: &str,
        target: &str,
        body: Option<u32>,
    ) -> Result<Response, Error> {
        let token = self.done.len() as u64 + 100;
        self.start(token, method, target, body)
            .expect("a connection should be free");
        self.run_until_done(self.done.len() + 1);
        let d = *self.done.last().unwrap();
        assert_eq!(d.token(), token);
        d.result()
    }

    pub fn fill_tx(&mut self, len: u32, pattern: u8) {
        for (i, b) in self.io.buf(TX)[..len as usize].iter_mut().enumerate() {
            *b = (i as u32).wrapping_mul(2654435761).to_le_bytes()[1] ^ pattern;
        }
    }
}

pub fn ok(status: u16, body_len: u32) -> impl Fn(Result<Response, Error>) {
    move |r| match r {
        Ok(resp) => assert_eq!((resp.status(), resp.body_len()), (status, body_len)),
        Err(e) => panic!("expected {status}, got {e:?}"),
    }
}

/// The length of the `NoSuchKey` document the server answers a GET of the
/// missing `key` with, as S3 does: its key is named in it.
pub const fn no_such_key_len(key: &str) -> u32 {
    let around = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>NoSuchKey</Code>\
        <Message>The specified key does not exist.</Message><Key></Key></Error>";
    (around.len() + key.len()) as u32
}

/// A response's status, body length and connection, to compare at once.
pub fn parts(r: Response) -> (u16, u32, u32) {
    (r.status(), r.body_len(), r.conn())
}
