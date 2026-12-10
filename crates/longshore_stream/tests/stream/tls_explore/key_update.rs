// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Stateright exploration of a TLS stream pair performing a bidirectional
//! `KeyUpdate` mid-transfer: client sends record 0, sends
//! `KeyUpdate(update_requested)`, sends record 1 under its new key, receives
//! the server's reciprocal `KeyUpdate(update_not_requested)` + reply under the
//! server's new key, then closes cleanly.

use crate::explore::{Bounds, Scenario, Seen, Stepped};
use crate::scenario::{FINISHED, FLIPPED_AFTER, FLIPPED_DURING, HOLDS, RESET};
use crate::world::{Flip, LEN};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::choose::{Asked, Chooser, Fault};
use longshore_common::sim::digest::{Digest, Digester};
use longshore_common::sim::{Faults, SimIo};
use longshore_stream::{Step, Stream, TlsError};
use longshore_tls::handshake::{ClientSetup, Handshake, ServerSetup};
use longshore_tls::seeded::{seed, CERT, KEY, NAME};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::OnceLock;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ClientCourse {
    Handshaking,
    SendingFirst,
    Updating,
    SendingSecond,
    ReadingReply,
    Closing,
    Finished,
    Tls(TlsError),
    Cut(i32),
    Stalled,
}

impl ClientCourse {
    fn ended(self) -> bool {
        !matches!(
            self,
            ClientCourse::Handshaking
                | ClientCourse::SendingFirst
                | ClientCourse::Updating
                | ClientCourse::SendingSecond
                | ClientCourse::ReadingReply
                | ClientCourse::Closing
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ServerCourse {
    Handshaking,
    ReadingData,
    Replying,
    ReadingClose,
    Finished,
    Tls(TlsError),
    Cut(i32),
    Stalled,
}

impl ServerCourse {
    fn ended(self) -> bool {
        !matches!(
            self,
            ServerCourse::Handshaking
                | ServerCourse::ReadingData
                | ServerCourse::Replying
                | ServerCourse::ReadingClose
        )
    }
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
}

impl KeyUpdateWorld {
    fn new(chooser: Chooser, faults: Faults) -> KeyUpdateWorld {
        seed(2);
        let (cs, ss) = setups();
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
        let mut out = Completions::new(16);
        let mut up = 0;
        while up < 2 {
            io.tick(true, &mut out).expect("tick");
            while let Some(c) = out.pop() {
                assert!(c.result() >= 0, "{c:?}");
                up += 1;
            }
        }
        io.buf(C_TX)[..2 * LEN as usize].copy_from_slice(&client_message());
        io.buf(S_RX)[2 * LEN as usize..2 * LEN as usize + REPLY_LEN as usize]
            .copy_from_slice(&server_reply());
        io.set_faults(faults);
        io.submit(PATIENCE, Op::Timeout { nanos: PATIENCE_NS })
            .expect("patience");
        let mut client = Stream::new(CLIENT, C_SEND, C_RECV)
            .with_tls_buffers(C_TLS_TX, C_TLS_RX, BUF, BUF, 4096);
        let mut server = Stream::new(SERVER, S_SEND, S_RECV)
            .with_tls_buffers(S_TLS_TX, S_TLS_RX, BUF, BUF, 4096);
        let c_hs = Handshake::client(cs, NAME).expect("client handshake");
        let s_hs = Handshake::server(ss).expect("server handshake");
        let c_step = client.start_handshake(&mut io, c_hs);
        let s_step = server.start_handshake(&mut io, s_hs);
        let mut w = KeyUpdateWorld {
            io,
            client,
            server,
            out,
            c: ClientCourse::Handshaking,
            s: ServerCourse::Handshaking,
            s_got: 0,
            c_got: 0,
            reset: false,
            flip: None,
            looked: 0,
            broken: None,
            ended: false,
        };
        if let Err(why) = w.client_step(c_step) {
            w.broken = Some(why);
        }
        if let Err(why) = w.server_step(s_step) {
            w.broken = Some(why);
        }
        w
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
                (Asked::Fault(Fault::BitFlip), 1) if self.flip.is_none() => {
                    let shook = matches!(self.c, ClientCourse::Handshaking);
                    self.flip = Some(if shook { Flip::During } else { Flip::After });
                }
                (Asked::Fault(Fault::Reset), 1) => self.reset = true,
                _ => {}
            }
        }
        self.looked = given.len();
    }

    fn client_step(&mut self, mut step: Step) -> Result<(), String> {
        loop {
            self.c = match (self.c, step) {
                (_, Step::Pending) => return Ok(()),
                (_, Step::Tls(e)) => ClientCourse::Tls(e),
                (_, Step::Done(r)) if r < 0 => ClientCourse::Cut(r),
                (ClientCourse::Handshaking, Step::Done(_)) => ClientCourse::SendingFirst,
                (ClientCourse::SendingFirst, Step::Done(_)) => ClientCourse::Updating,
                (ClientCourse::Updating, Step::Done(_)) => ClientCourse::SendingSecond,
                (ClientCourse::SendingSecond, Step::Done(_)) => ClientCourse::ReadingReply,
                (ClientCourse::ReadingReply, Step::Done(0)) => ClientCourse::Cut(0),
                (ClientCourse::ReadingReply, Step::Done(n)) => {
                    let n = n.unsigned_abs();
                    let (from, to) = (self.c_got as usize, (self.c_got + n) as usize);
                    if to > REPLY_LEN as usize
                        || self.io.buf(C_RX)[from..to] != server_reply()[from..to]
                    {
                        return Err(format!("client reply mismatch {from}..{to}"));
                    }
                    self.c_got += n;
                    if self.c_got == REPLY_LEN {
                        // RFC 8446 §4.6.3: the server MUST have rotated its tx keys before
                        // sending application data after receiving KeyUpdate(update_requested).
                        if self.client.rx_key_updates() == 0 {
                            return Err("server replied without reciprocal KeyUpdate".to_string());
                        }
                        ClientCourse::Closing
                    } else {
                        ClientCourse::ReadingReply
                    }
                }
                (ClientCourse::Closing, Step::Done(_)) => ClientCourse::Finished,
                (c, Step::Done(_)) => c,
            };
            match self.c {
                ClientCourse::SendingFirst => {
                    self.client.send(&mut self.io, C_TX, 0, LEN, 4096);
                    return Ok(());
                }
                ClientCourse::Updating => {
                    step = self.client.send_key_update(&mut self.io, true);
                }
                ClientCourse::SendingSecond => {
                    self.client.send(&mut self.io, C_TX, LEN, LEN, 4096);
                    return Ok(());
                }
                ClientCourse::ReadingReply => {
                    step = self
                        .client
                        .recv(&mut self.io, C_RX, self.c_got, REPLY_LEN - self.c_got);
                }
                ClientCourse::Closing => {
                    self.client.send_alert(&mut self.io, C_TX, 2 * LEN, 1, 0);
                    return Ok(());
                }
                ClientCourse::Finished
                | ClientCourse::Tls(_)
                | ClientCourse::Cut(_)
                | ClientCourse::Stalled => {
                    self.io
                        .submit(C_CLOSE, Op::Close { sock: CLIENT })
                        .expect("close");
                    return Ok(());
                }
                ClientCourse::Handshaking => return Ok(()),
            }
        }
    }

    fn server_step(&mut self, mut step: Step) -> Result<(), String> {
        loop {
            self.s = match (self.s, step) {
                (_, Step::Pending) => return Ok(()),
                (_, Step::Tls(e)) => ServerCourse::Tls(e),
                (_, Step::Done(r)) if r < 0 => ServerCourse::Cut(r),
                (ServerCourse::Handshaking, Step::Done(_)) => ServerCourse::ReadingData,
                (ServerCourse::ReadingData, Step::Done(0)) => ServerCourse::Cut(0),
                (ServerCourse::ReadingData, Step::Done(n)) => {
                    let n = n.unsigned_abs();
                    let (from, to) = (self.s_got as usize, (self.s_got + n) as usize);
                    if to > 2 * LEN as usize
                        || self.io.buf(S_RX)[from..to] != client_message()[from..to]
                    {
                        return Err(format!("server data mismatch {from}..{to}"));
                    }
                    self.s_got += n;
                    if self.s_got == 2 * LEN {
                        ServerCourse::Replying
                    } else {
                        ServerCourse::ReadingData
                    }
                }
                (ServerCourse::Replying, Step::Done(_)) => ServerCourse::ReadingClose,
                (ServerCourse::ReadingClose, Step::Done(0)) if self.server.peer_closed() => {
                    ServerCourse::Finished
                }
                (ServerCourse::ReadingClose, Step::Done(_)) => ServerCourse::Cut(0),
                (s, Step::Done(_)) => s,
            };
            match self.s {
                ServerCourse::ReadingData => {
                    let max = PIECE.min(2 * LEN - self.s_got);
                    step = self.server.recv(&mut self.io, S_RX, self.s_got, max);
                }
                ServerCourse::Replying => {
                    self.server
                        .send(&mut self.io, S_RX, 2 * LEN, REPLY_LEN, 4096);
                    return Ok(());
                }
                ServerCourse::ReadingClose => {
                    step = self.server.recv(&mut self.io, S_RX, 0, PIECE);
                }
                ServerCourse::Finished
                | ServerCourse::Tls(_)
                | ServerCourse::Cut(_)
                | ServerCourse::Stalled => {
                    self.io
                        .submit(S_CLOSE, Op::Close { sock: SERVER })
                        .expect("close");
                    return Ok(());
                }
                ServerCourse::Handshaking => return Ok(()),
            }
        }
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
    type Run = KeyUpdateWorld;

    fn build(&self, chooser: Chooser) -> KeyUpdateWorld {
        KeyUpdateWorld::new(chooser, self.faults)
    }

    fn chooser<'r>(&self, w: &'r KeyUpdateWorld) -> &'r Chooser {
        w.io.chooser()
    }

    fn in_arena(&self) -> bool {
        false
    }

    fn step(&self, w: &mut KeyUpdateWorld) -> Stepped {
        let outcome = if w.over() { w.judge() } else { w.tick() };
        match outcome {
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
    }

    fn digest(&self, w: &KeyUpdateWorld, d: &mut Digester) {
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
