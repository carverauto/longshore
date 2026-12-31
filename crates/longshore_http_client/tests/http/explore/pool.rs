// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The pool scenario: the world, the driver's step, the digest, and what
//! is seen at each quiet point.

use super::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use longshore_common::digest::Digest;
use longshore_common::digest::Digester;
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_http_client::client::{self, Client, Done, Error, Handled, Phase, Request};
use longshore_http_client::server::{self, Server};
use longshore_sim::choose::{Asked, Chooser, Fault};
use longshore_sim::{Faults, SimIo};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

const CONNS: u32 = 2;
const SERVER_CONNS: u32 = 3;
const BUF: u32 = 4096;
const MS: u64 = 1_000_000;
const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);
const HEARTBEAT: u64 = 1 << 50;
/// Client heads 0..2, server (head, body) pairs 2..8, then the requests'.
const BODY_A: BufId = BufId::new(2 + 2 * SERVER_CONNS);
const BODY_B: BufId = BufId::new(3 + 2 * SERVER_CONNS);
const RX: BufId = BufId::new(4 + 2 * SERVER_CONNS);
const BODY_LEN: u32 = 300;
const LIMITS: Limits = Limits::BASE
    .with_sockets_max(1 + CONNS + SERVER_CONNS)
    .with_buffers(5 + 2 * SERVER_CONNS)
    .with_buffer_size(BUF)
    .with_ops_max(2 * CONNS + 2 * SERVER_CONNS + 4);
const REQUESTS: usize = 3;

pub const ONCE: &str = "each request ends exactly once";
pub const STORED: &str = "a response that ends well carries what the server stored";
pub const ONE_EACH: &str = "no connection carries two requests";
pub const NOT_REUSED: &str = "a connection whose request failed is not used again unopened";
pub const COUNTED: &str = "the count in flight is the requests started and not ended";
pub const OWNED: &str = "every completion has an owner";
const INVARIANTS: [&str; 6] = [ONCE, STORED, ONE_EACH, NOT_REUSED, COUNTED, OWNED];

pub const CASES: [&str; 8] = [
    "a reset while a request is being sent",
    "a reset while a response head is being received",
    "a reset while a response body is being received",
    "a short send in a request head",
    "a short send in a request body",
    "a partial receive in a response head",
    "a partial receive in a response body",
    "a request that succeeds on a connection that had failed",
];

/// The cases one fault can reach, by index into [`CASES`].
pub const ONE_FAULT: [usize; 6] = [0, 1, 3, 4, 5, 7];
const ONE_FAULT_NAMES: [&str; 6] = [CASES[0], CASES[1], CASES[3], CASES[4], CASES[5], CASES[7]];

/// The pool, its server, which faults may fire, which cases must be
/// reached, and how far to look.
#[derive(Clone, Copy)]
pub struct Pool {
    bounds: Bounds,
    faults: Faults,
    cases: &'static [usize],
    names: &'static [&'static str],
}

impl Pool {
    /// Every kind of fault, and no case required.
    pub fn new(bounds: Bounds) -> Pool {
        Pool {
            bounds,
            faults: every_fault(),
            cases: &[],
            names: &[],
        }
    }

    /// Only these faults.
    pub fn faults(mut self, faults: Faults) -> Pool {
        self.faults = faults;
        self
    }

    /// Require the cases one fault can reach.
    pub fn one_fault_cases(mut self) -> Pool {
        (self.cases, self.names) = (&ONE_FAULT, &ONE_FAULT_NAMES);
        self
    }

    /// Require every case.
    pub fn all_cases(mut self) -> Pool {
        (self.cases, self.names) = (&ALL, &CASES);
        self
    }
}

const ALL: [usize; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

/// One run: the simulator, the client and server, and the driver's books.
pub struct World {
    io: SimIo,
    client: Client,
    server: Server,
    out: Completions,
    started: usize,
    ended: [Option<Result<(u16, u32), String>>; REQUESTS],
    broken: u16,
    /// Each connection had a request fail since it last opened.
    failed: [bool; CONNS as usize],
    /// Each connection has had a request fail on it at some time.
    replaced: [bool; CONNS as usize],
    asked_seen: usize,
    cases: u16,
}

fn request(i: usize) -> Request<'static> {
    let req = |method, target| Request::new(method, target, "objects.test", 0, ADDR);
    match i {
        0 => req("PUT", "/a").with_body(Some((BODY_A, BODY_LEN))),
        1 => req("PUT", "/b").with_body(Some((BODY_B, BODY_LEN))),
        _ => req("GET", "/a").with_response_buf(Some(RX)),
    }
}

/// Every fault the pilot places: connect refusals, resets, short sends,
/// partial receives and delays.
pub fn every_fault() -> Faults {
    let on = 100_000;
    Faults::NONE
        .with_connect_refused(on)
        .with_reset(on)
        .with_short_send(on)
        .with_partial_recv(on)
        .with_delay(on)
}

impl World {
    fn new(chooser: Chooser, faults: Faults) -> World {
        let mut io = SimIo::with_chooser(LIMITS, 1, faults, chooser);
        let cfg = server::ServerConfig::builder(
            Sock::new(0),
            SERVER_CONNS,
            1 + CONNS,
            CONNS,
            BUF,
            2 << 40,
        )
        .head_max(2048)
        .objects_max(4)
        .build()
        .expect("server config");
        let mut server = Server::new(cfg);
        let _: SocketAddr = server.start(&mut io, ADDR).expect("server starts");
        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
            .expect("heartbeat");
        for (buf, seed) in [(BODY_A, 0x11u8), (BODY_B, 0x5a)] {
            for (k, b) in io.buf(buf)[..BODY_LEN as usize].iter_mut().enumerate() {
                *b = (k as u8).wrapping_mul(31) ^ seed;
            }
        }
        let client = Client::new(
            client::ClientConfig::builder(CONNS, 1, 0, BUF, 1 << 40)
                .head_max(2048)
                .max_age_ns(10_000 * MS)
                .max_requests(1000)
                .request_timeout_ns(2_000 * MS)
                .build()
                .expect("client config"),
        );
        World {
            io,
            client,
            server,
            out: Completions::new(32),
            started: 0,
            ended: [None, None, None],
            broken: 0,
            failed: [false; CONNS as usize],
            replaced: [false; CONNS as usize],
            asked_seen: 0,
            cases: 0,
        }
    }

    fn ended(&self) -> usize {
        self.ended.iter().filter(|e| e.is_some()).count()
    }

    fn settled(&self) -> bool {
        self.ended() == REQUESTS
            && self.client.in_flight() == 0
            && self
                .client
                .phases()
                .all(|(p, _)| matches!(p, Phase::Idle | Phase::Closed))
    }
}

#[path = "pool_step.rs"]
mod step;

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Pool {}

impl Scenario for Pool {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        World::new(chooser, self.faults)
    }

    fn chooser<'r>(&self, run: &'r World) -> &'r Chooser {
        run.io.chooser()
    }

    fn chooser_mut<'r>(&self, run: &'r mut World) -> &'r mut Chooser {
        run.io.chooser_mut()
    }

    /// The simulator, the client and the server have no equality: two
    /// worlds that reach one digest are compared by what they do next.
    fn same(&self, _: &World, _: &World) -> Option<bool> {
        None
    }

    fn step(&self, run: &mut World) -> Stepped {
        step::step(run)
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, run: &World, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        let live: Vec<(BufId, u32, u32)> = run
            .client
            .live_buffers()
            .chain(run.server.live_buffers())
            .collect();
        let mut scratch: Vec<BufId> = live.iter().map(|&(buf, _, _)| buf).collect();
        // The GET's buffer is read once, when it ends.
        if run.ended[2].is_some() {
            scratch.push(RX);
        }
        run.io.digest_except(&scratch, d);
        for (buf, from, to) in live {
            d.add(&(buf, from, to));
            d.add(&run.io.peek(buf)[from as usize..to as usize]);
        }
        run.client.digest(d);
        run.server.digest(d);
        d.add(&run.started);
        d.add(&run.ended);
        d.add(&run.broken);
        d.add(&run.failed);
        d.add(&run.replaced);
        into.add(&d.digest());
    }

    fn seen(&self, run: &World) -> Seen {
        step::seen(run, self.cases)
    }

    fn invariants(&self) -> &'static [&'static str] {
        &INVARIANTS
    }

    fn cases(&self) -> &'static [&'static str] {
        self.names
    }

    fn bounds(&self) -> Bounds {
        self.bounds
    }
}

/// The faults that fired in the decisions from `from` on.
fn fired(io: &SimIo, from: usize) -> (u16, usize) {
    let script = io.chooser().script().expect("scripted");
    let mut faults = 0u16;
    for (d, &answer) in script.asked()[from..].iter().zip(&script.given()[from..]) {
        if let Asked::Fault(f) = d.asked() {
            if answer == 1 {
                faults |= 1 << fault_bit(f);
            }
        }
    }
    (faults, script.asked().len())
}

fn fault_bit(f: Fault) -> u32 {
    match f {
        Fault::RESET => 0,
        Fault::SHORT_SEND => 1,
        Fault::PARTIAL_RECV => 2,
        _ => 3,
    }
}

/// What a done request is recorded as: its status and body length, or its
/// error.
fn outcome(d: &Done) -> Result<(u16, u32), String> {
    d.result()
        .map(|r| (r.status(), r.body_len()))
        .map_err(|e: Error| format!("{e:?}"))
}

/// Whether a handled completion finished a request.
fn finished(h: Handled) -> Option<Done> {
    match h {
        Handled::Done(d) => Some(d),
        Handled::Pending | Handled::NotMine => None,
    }
}
