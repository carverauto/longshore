// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The exploration of a TLS stream pair performing a bidirectional
//! `KeyUpdate` mid-transfer: client sends record 0, sends
//! `KeyUpdate(update_requested)`, sends record 1 under its new key, receives
//! the server's reciprocal `KeyUpdate(update_not_requested)` + reply under the
//! server's new key, then closes cleanly.

use crate::explore::{self, Bounds, Scenario, Seen, Stepped};
use crate::scenario::{FINISHED, FLIPPED_AFTER, FLIPPED_DURING, HOLDS, RESET};
use crate::world::{Flip, LEN};
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_sim::choose::{Asked, Chooser, Fault, LongshoreFaults};
use longshore_sim::{Faults, SimIo};
use longshore_stream::Stream;
use longshore_tls::handshake::{ClientSetup, Handshake, ServerSetup};
use longshore_tls::seeded::{seed, state, CERT, KEY, NAME};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::OnceLock;

#[path = "key_update_courses.rs"]
mod courses;
use courses::{ClientCourse, ServerCourse};

const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 31)), 443);
const BUF: u32 = 64 * 1024;
const LISTENER: Sock = Sock::new(0);
const CLIENT: Sock = Sock::new(1);
const SERVER: Sock = Sock::new(2);

const C_CONN: Token = Token::new(1);
const C_SEND: Token = Token::new(2);
const C_RECV: Token = Token::new(3);
const S_ACCEPT: Token = Token::new(4);
const S_SEND: Token = Token::new(5);
const S_RECV: Token = Token::new(6);
const C_CLOSE: Token = Token::new(7);
const S_CLOSE: Token = Token::new(8);
const PATIENCE: Token = Token::new(9);

const C_TLS_TX: BufId = BufId::new(0);
const C_TLS_RX: BufId = BufId::new(1);
const S_TLS_TX: BufId = BufId::new(2);
const S_TLS_RX: BufId = BufId::new(3);
const TLS_BUFS: [BufId; 4] = [C_TLS_TX, C_TLS_RX, S_TLS_TX, S_TLS_RX];
const C_TX: BufId = BufId::new(4);
const S_RX: BufId = BufId::new(5);
const C_RX: BufId = BufId::new(6);

const PIECE: u32 = 64;
const REPLY_LEN: u32 = 64;
const PATIENCE_NS: u64 = 50_000_000;

const LIMITS: Limits = Limits::BASE
    .with_sockets_max(3)
    .with_buffers(7)
    .with_buffer_size(BUF)
    .with_ops_max(10);

const INVARIANTS: [&str; 1] = [HOLDS];
const CASES: [&str; 4] = [FINISHED, FLIPPED_DURING, FLIPPED_AFTER, RESET];

fn client_message() -> [u8; 2 * LEN as usize] {
    let mut m = [0u8; 2 * LEN as usize];
    for (i, b) in m.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(37) ^ 0xa5;
    }
    m
}

fn server_reply() -> [u8; REPLY_LEN as usize] {
    let mut m = [0u8; REPLY_LEN as usize];
    for (i, b) in m.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(53) ^ 0x3c;
    }
    m
}

fn setups() -> &'static (ClientSetup, ServerSetup) {
    static SETUPS: OnceLock<(ClientSetup, ServerSetup)> = OnceLock::new();
    SETUPS.get_or_init(|| {
        (
            ClientSetup::seeded(&[CERT]).expect("client setup"),
            ServerSetup::seeded(&[CERT], KEY).expect("server setup"),
        )
    })
}

pub struct KeyUpdateWorld {
    io: SimIo,
    client: Stream,
    server: Stream,
    out: Completions,
    c: ClientCourse,
    s: ServerCourse,
    s_got: u32,
    c_got: u32,
    reset: bool,
    flip: Option<Flip>,
    looked: usize,
    broken: Option<String>,
    ended: bool,
    /// The faults turned on once connected.
    faults: Faults,
    /// Whether the first step has connected the pair.
    connected: bool,
    /// Where this world's seeded sequence stands between its steps.
    draws: u64,
}

impl KeyUpdateWorld {
    /// A listener, an accept and a connect submitted; the first step
    /// connects (`connect`). The thread's seed is set first, so the run is
    /// the same at every replay.
    fn new(chooser: Chooser, faults: Faults) -> KeyUpdateWorld {
        seed(2);
        let mut io = SimIo::with_chooser(LIMITS, 2, Faults::NONE, chooser);
        let _: SocketAddr = io.listen(LISTENER, ADDR).expect("listen");
        io.submit(
            S_ACCEPT,
            Op::Accept {
                listener: LISTENER,
                sock: SERVER,
            },
        )
        .expect("accept");
        io.submit(
            C_CONN,
            Op::Connect {
                sock: CLIENT,
                addr: ADDR,
            },
        )
        .expect("connect");
        KeyUpdateWorld {
            io,
            client: Stream::new(CLIENT, C_SEND, C_RECV)
                .with_tls_buffers(C_TLS_TX, C_TLS_RX, BUF, BUF, 4096),
            server: Stream::new(SERVER, S_SEND, S_RECV)
                .with_tls_buffers(S_TLS_TX, S_TLS_RX, BUF, BUF, 4096),
            out: Completions::new(16),
            c: ClientCourse::Handshaking,
            s: ServerCourse::Handshaking,
            s_got: 0,
            c_got: 0,
            reset: false,
            flip: None,
            looked: 0,
            broken: None,
            ended: false,
            faults,
            connected: false,
            draws: state(),
        }
    }

    /// The first step: connected without faults, then the faults on, and
    /// both handshakes started. A build may not ask the chooser, and the
    /// order of the two connections' completions is one of its decisions.
    fn connect(&mut self) {
        let (cs, ss) = setups();
        let io = &mut self.io;
        let mut up = 0;
        while up < 2 {
            io.tick(true, &mut self.out).expect("tick");
            while let Some(c) = self.out.pop() {
                assert!(c.result() >= 0, "{c:?}");
                up += 1;
            }
        }
        io.buf(C_TX)[..2 * LEN as usize].copy_from_slice(&client_message());
        io.buf(S_RX)[2 * LEN as usize..2 * LEN as usize + REPLY_LEN as usize]
            .copy_from_slice(&server_reply());
        io.set_faults(self.faults);
        io.submit(PATIENCE, Op::Timeout { nanos: PATIENCE_NS })
            .expect("patience");
        let c_hs = Handshake::client(cs, NAME).expect("client handshake");
        let s_hs = Handshake::server(ss).expect("server handshake");
        let c_step = self.client.start_handshake(io, c_hs);
        let s_step = self.server.start_handshake(io, s_hs);
        self.connected = true;
        if let Err(why) = self.client_step(c_step) {
            self.broken = Some(why);
        }
        if let Err(why) = self.server_step(s_step) {
            self.broken = Some(why);
        }
    }

    fn over(&self) -> bool {
        self.c.ended() && self.s.ended()
    }

    fn tick(&mut self) -> Result<(), String> {
        self.io
            .tick(true, &mut self.out)
            .map_err(|e| format!("tick: {e:?}"))?;
        self.note_faults();
        while let Some(c) = self.out.pop() {
            let r = c.result();
            match c.token() {
                C_SEND | C_RECV if !self.c.ended() => {
                    let step = if self.c == ClientCourse::Handshaking {
                        self.client
                            .on_handshake(&mut self.io, c.token() == C_SEND, r)
                    } else if c.token() == C_SEND {
                        self.client.on_send(&mut self.io, r)
                    } else {
                        self.client.on_recv(&mut self.io, r)
                    };
                    self.client_step(step)?;
                }
                S_SEND | S_RECV if !self.s.ended() => {
                    let step = if self.s == ServerCourse::Handshaking {
                        self.server
                            .on_handshake(&mut self.io, c.token() == S_SEND, r)
                    } else if c.token() == S_SEND {
                        self.server.on_send(&mut self.io, r)
                    } else {
                        self.server.on_recv(&mut self.io, r)
                    };
                    self.server_step(step)?;
                }
                PATIENCE => {
                    if !self.c.ended() {
                        self.c = ClientCourse::Stalled;
                    }
                    if !self.s.ended() {
                        self.s = ServerCourse::Stalled;
                    }
                }
                C_SEND | C_RECV | S_SEND | S_RECV | C_CLOSE | S_CLOSE => {}
                other => return Err(format!("unrouted completion {other:?}")),
            }
        }
        Ok(())
    }

    fn note_faults(&mut self) {
        let Some(script) = self.io.chooser().script() else {
            return;
        };
        let (asked, given) = (script.asked(), script.given());
        for (d, a) in asked.iter().zip(given).skip(self.looked) {
            match (d.asked(), *a) {
                (Asked::Fault(Fault::BIT_FLIP), 1) if self.flip.is_none() => {
                    let shook = matches!(self.c, ClientCourse::Handshaking);
                    self.flip = Some(if shook { Flip::During } else { Flip::After });
                }
                (Asked::Fault(Fault::RESET), 1) => self.reset = true,
                _ => {}
            }
        }
        self.looked = given.len();
    }

    fn judge(&self) -> Result<(), String> {
        let fine = match (self.reset, self.flip) {
            (true, _) | (false, Some(Flip::During)) => true,
            (false, None) => {
                self.c == ClientCourse::Finished
                    && self.s == ServerCourse::Finished
                    && self.client.tx_key_updates() == 1
                    && self.client.rx_key_updates() == 1
                    && self.server.rx_key_updates() == 1
                    && self.server.tx_key_updates() == 1
            }
            (false, Some(Flip::After)) => {
                self.c != ClientCourse::Finished || self.s != ServerCourse::Finished
            }
        };
        if fine {
            Ok(())
        } else {
            Err(format!(
                "client {:?} (tx_ku={}, rx_ku={}), server {:?} (tx_ku={}, rx_ku={}), reset={}, flip={:?}",
                self.c,
                self.client.tx_key_updates(),
                self.client.rx_key_updates(),
                self.s,
                self.server.tx_key_updates(),
                self.server.rx_key_updates(),
                self.reset,
                self.flip
            ))
        }
    }
}

#[derive(Clone)]
pub struct KeyUpdatePairs {
    bounds: Bounds,
    faults: Faults,
    cases: &'static [&'static str],
}

impl KeyUpdatePairs {
    pub fn new(faults: Faults, bounds: Bounds) -> KeyUpdatePairs {
        KeyUpdatePairs {
            bounds,
            faults,
            cases: &[],
        }
    }

    pub fn cases(mut self, cases: &'static [&'static str]) -> KeyUpdatePairs {
        self.cases = cases;
        self
    }
}

impl Scenario for KeyUpdatePairs {
    type World = KeyUpdateWorld;

    fn build(&self, chooser: Chooser) -> KeyUpdateWorld {
        KeyUpdateWorld::new(chooser, self.faults)
    }

    fn chooser<'r>(&self, w: &'r KeyUpdateWorld) -> &'r Chooser {
        w.io.chooser()
    }

    fn chooser_mut<'r>(&self, w: &'r mut KeyUpdateWorld) -> &'r mut Chooser {
        w.io.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &KeyUpdateWorld, _: &KeyUpdateWorld) -> Option<bool> {
        None
    }

    /// A step on the world's own seeded sequence: other worlds the
    /// explorer builds and steps on this thread in between draw from it
    /// too.
    fn step(&self, w: &mut KeyUpdateWorld) -> Stepped {
        seed(w.draws);
        let stepped = if w.connected {
            match if w.over() { w.judge() } else { w.tick() } {
                Ok(()) if w.over() && !w.ended && w.judge().is_ok() => {
                    w.ended = true;
                    Stepped::Ended
                }
                Ok(()) => Stepped::Going,
                Err(why) => {
                    w.broken = Some(why);
                    Stepped::Ended
                }
            }
        } else {
            w.connect();
            Stepped::Going
        };
        w.draws = state();
        stepped
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, w: &KeyUpdateWorld, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        let KeyUpdateWorld {
            io,
            client,
            server,
            out,
            c,
            s,
            s_got,
            c_got,
            reset,
            flip,
            looked: _,
            broken,
            ended,
            faults: _,
            connected,
            draws,
        } = w;
        io.digest_except(&TLS_BUFS, d);
        for (b, from, to) in client.live().into_iter().chain(server.live()) {
            d.add(&(b, from, to));
            d.add(&io.peek(b)[from as usize..to as usize]);
        }
        client.digest(d);
        server.digest(d);
        out.digest(d);
        d.add(&(c, s, s_got, c_got, reset, flip, broken.is_some(), ended));
        d.add(&(connected, draws));
        into.add(&d.digest());
    }

    fn seen(&self, w: &KeyUpdateWorld) -> Seen {
        let mut seen = Seen::new().settled(w.ended);
        if w.broken.is_some() {
            seen = seen.broken(0);
        }
        let reached = [
            w.c == ClientCourse::Finished && w.s == ServerCourse::Finished,
            w.flip == Some(Flip::During) && w.over(),
            w.flip == Some(Flip::After) && w.over(),
            w.reset,
        ];
        for (i, name) in CASES.iter().enumerate() {
            if let (true, Some(at)) = (reached[i], self.cases.iter().position(|c| c == name)) {
                seen = seen.reached(at);
            }
        }
        seen
    }

    fn invariants(&self) -> &'static [&'static str] {
        &INVARIANTS
    }

    fn cases(&self) -> &'static [&'static str] {
        self.cases
    }

    fn bounds(&self) -> Bounds {
        self.bounds
    }
}
