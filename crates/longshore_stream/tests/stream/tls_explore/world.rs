// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One run: a client and a server stream connected on the simulator, each
//! side driven by a fixed course. Both handshake; the client sends two
//! records, then a close; the server reads in pieces smaller than a
//! record until the close. Whatever the network does is the explorer's.

use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_sim::choose::{Asked, Chooser, Fault, LongshoreFaults};
use longshore_sim::{Faults, SimIo};
use longshore_stream::{Step, Stream, TlsError};
use longshore_tls::handshake::{ClientSetup, Handshake, ServerSetup};
use longshore_tls::seeded::{seed, state, CERT, KEY, NAME};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::OnceLock;

const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 30)), 443);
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
/// The streams' TLS buffers.
pub const TLS_BUFS: [BufId; 4] = [C_TLS_TX, C_TLS_RX, S_TLS_TX, S_TLS_RX];
/// What the client sends, and the scratch of its close alert.
const C_TX: BufId = BufId::new(4);
/// Where the server reads to.
const S_RX: BufId = BufId::new(5);

/// Each record's content; the server reads at most `PIECE` at a time, so
/// a record is opened where it lies and handed out in two goes.
pub const LEN: u32 = 100;
const PIECE: u32 = 64;
/// How long a side waits for the network before it gives up: well past
/// the longest a run takes.
const PATIENCE_NS: u64 = 50_000_000;

const LIMITS: Limits = Limits::BASE
    .with_sockets_max(3)
    .with_buffers(6)
    .with_buffer_size(BUF)
    .with_ops_max(10);

/// The client's bytes: its two records.
fn message() -> [u8; 2 * LEN as usize] {
    let mut m = [0u8; 2 * LEN as usize];
    for (i, b) in m.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(37) ^ 0xa5;
    }
    m
}

/// Where a side's course stands, or how it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Course {
    Handshaking,
    /// The client: record `i` in flight, or (`i` = 2) its close.
    Sending(u8),
    /// The server: reading.
    Reading,
    /// All sent and the close with it; or, for the server, the close seen.
    Finished,
    /// The stream reported a TLS failure.
    Tls(TlsError),
    /// The connection failed: an errno, or the end of the stream without
    /// a close.
    Cut(i32),
    /// Waited past its patience.
    Stalled,
}

impl Course {
    pub fn ended(self) -> bool {
        !matches!(
            self,
            Course::Handshaking | Course::Sending(_) | Course::Reading
        )
    }
}

/// When the one flip of a run reached the wire: before the client's
/// handshake ended, or after.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Flip {
    During,
    After,
}

/// The seeded setups: no state of their own, the seed's sequence is the
/// thread's, so one pair serves every run.
fn setups() -> &'static (ClientSetup, ServerSetup) {
    static SETUPS: OnceLock<(ClientSetup, ServerSetup)> = OnceLock::new();
    SETUPS.get_or_init(|| {
        (
            ClientSetup::seeded(&[CERT]).expect("client setup"),
            ServerSetup::seeded(&[CERT], KEY).expect("server setup"),
        )
    })
}

pub struct World {
    pub io: SimIo,
    pub client: Stream,
    pub server: Stream,
    pub out: Completions,
    pub c: Course,
    pub s: Course,
    /// Plaintext bytes the client has handed to its stream.
    pub given: u32,
    /// Plaintext bytes the server has received.
    pub got: u32,
    /// Whether a fault of each kind fired, and the flip's time.
    pub reset: bool,
    pub flip: Option<Flip>,
    /// Decisions of the chooser already looked through for faults.
    pub looked: usize,
    pub broken: Option<String>,
    pub ended: bool,
    /// The faults turned on once connected.
    pub faults: Faults,
    /// Whether the first step has connected the pair.
    pub connected: bool,
    /// Where this world's seeded sequence stands between its steps.
    pub draws: u64,
}

impl World {
    /// A listener, an accept and a connect submitted; the first step
    /// connects (`connect`). The thread's seed is set first, so the run is
    /// the same at every replay.
    pub fn new(chooser: Chooser, faults: Faults) -> World {
        seed(1);
        let mut io = SimIo::with_chooser(LIMITS, 1, Faults::NONE, chooser);
        let _: SocketAddr = io.listen(LISTENER, ADDR).expect("listen");
        let accept = Op::Accept {
            listener: LISTENER,
            sock: SERVER,
        };
        io.submit(S_ACCEPT, accept).expect("accept");
        let connect = Op::Connect {
            sock: CLIENT,
            addr: ADDR,
        };
        io.submit(C_CONN, connect).expect("connect");
        World {
            io,
            client: Stream::new(CLIENT, C_SEND, C_RECV)
                .with_tls_buffers(C_TLS_TX, C_TLS_RX, BUF, BUF, 4096),
            server: Stream::new(SERVER, S_SEND, S_RECV)
                .with_tls_buffers(S_TLS_TX, S_TLS_RX, BUF, BUF, 4096),
            out: Completions::new(16),
            c: Course::Handshaking,
            s: Course::Handshaking,
            given: 0,
            got: 0,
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
    pub fn connect(&mut self) {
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
        io.buf(C_TX)[..2 * LEN as usize].copy_from_slice(&message());
        io.set_faults(self.faults);
        io.submit(PATIENCE, Op::Timeout { nanos: PATIENCE_NS })
            .expect("patience");
        let c_hs = Handshake::client(cs, NAME).expect("client handshake");
        let s_hs = Handshake::server(ss).expect("server handshake");
        let c_step = self.client.start_handshake(io, c_hs);
        let s_step = self.server.start_handshake(io, s_hs);
        self.connected = true;
        self.client_step(c_step);
        if let Err(why) = self.server_step(s_step) {
            self.broken = Some(why);
        }
    }

    /// Both sides have ended.
    pub fn over(&self) -> bool {
        self.c.ended() && self.s.ended()
    }

    /// One tick: the faults it fired noted, its completions handed out.
    pub fn tick(&mut self) -> Result<(), String> {
        self.io
            .tick(true, &mut self.out)
            .map_err(|e| format!("tick: {e:?}"))?;
        self.note_faults();
        while let Some(c) = self.out.pop() {
            let r = c.result();
            match c.token() {
                C_SEND | C_RECV if !self.c.ended() => {
                    let step = if self.c == Course::Handshaking {
                        self.client
                            .on_handshake(&mut self.io, c.token() == C_SEND, r)
                    } else {
                        self.client.on_send(&mut self.io, r)
                    };
                    self.client_step(step);
                }
                S_SEND | S_RECV if !self.s.ended() => {
                    let step = if self.s == Course::Handshaking {
                        self.server
                            .on_handshake(&mut self.io, c.token() == S_SEND, r)
                    } else {
                        self.server.on_recv(&mut self.io, r)
                    };
                    self.server_step(step)?;
                }
                PATIENCE => {
                    for course in [&mut self.c, &mut self.s] {
                        if !course.ended() {
                            *course = Course::Stalled;
                        }
                    }
                }
                // What is left of a side that has ended, and closes.
                C_SEND | C_RECV | S_SEND | S_RECV | C_CLOSE | S_CLOSE => {}
                other => return Err(format!("unrouted completion {other:?}")),
            }
        }
        Ok(())
    }

    /// The faults fired since last looked: a reset, and when a flip came.
    fn note_faults(&mut self) {
        let Some(script) = self.io.chooser().script() else {
            return;
        };
        let (asked, given) = (script.asked(), script.given());
        for (d, a) in asked.iter().zip(given).skip(self.looked) {
            match (d.asked(), *a) {
                (Asked::Fault(Fault::BIT_FLIP), 1) if self.flip.is_none() => {
                    let shook = matches!(self.c, Course::Handshaking);
                    self.flip = Some(if shook { Flip::During } else { Flip::After });
                }
                (Asked::Fault(Fault::RESET), 1) => self.reset = true,
                _ => {}
            }
        }
        self.looked = given.len();
    }

    /// The client's course after `step`.
    fn client_step(&mut self, step: Step) {
        self.c = match (self.c, step) {
            (_, Step::Pending) => return,
            (_, Step::Tls(e)) => Course::Tls(e),
            (_, Step::Done(r)) if r < 0 => Course::Cut(r),
            (Course::Handshaking, Step::Done(_)) => Course::Sending(0),
            (Course::Sending(i), Step::Done(_)) if i < 2 => Course::Sending(i + 1),
            (Course::Sending(_), Step::Done(_)) => Course::Finished,
            (c, Step::Done(_)) => c,
        };
        match self.c {
            Course::Sending(i) if i < 2 => {
                let off = u32::from(i) * LEN;
                self.given += LEN;
                self.client.send(&mut self.io, C_TX, off, LEN, 4096);
            }
            // The close: a warning-level close_notify.
            Course::Sending(_) => self.client.send_alert(&mut self.io, C_TX, 2 * LEN, 1, 0),
            Course::Finished | Course::Tls(_) | Course::Cut(_) | Course::Stalled => {
                self.close(C_CLOSE, CLIENT);
            }
            Course::Handshaking | Course::Reading => {}
        }
    }

    /// The server's course after `step`, what it received judged.
    fn server_step(&mut self, mut step: Step) -> Result<(), String> {
        loop {
            self.s = match (self.s, step) {
                (_, Step::Pending) => return Ok(()),
                (_, Step::Tls(e)) => Course::Tls(e),
                (_, Step::Done(r)) if r < 0 => Course::Cut(r),
                (Course::Handshaking, Step::Done(_)) => Course::Reading,
                (Course::Reading, Step::Done(0)) if self.server.peer_closed() => {
                    if self.got != 2 * LEN {
                        return Err(format!(
                            "the close came after {} bytes of {}",
                            self.got,
                            2 * LEN
                        ));
                    }
                    Course::Finished
                }
                (Course::Reading, Step::Done(0)) => Course::Cut(0),
                (Course::Reading, Step::Done(n)) => {
                    self.received(n.unsigned_abs())?;
                    Course::Reading
                }
                (c, Step::Done(_)) => c,
            };
            if self.s.ended() {
                self.close(S_CLOSE, SERVER);
                return Ok(());
            }
            let max = PIECE.min(BUF - self.got);
            step = self.server.recv(&mut self.io, S_RX, self.got, max);
        }
    }

    /// `n` more bytes received: they must be the next the client sent.
    fn received(&mut self, n: u32) -> Result<(), String> {
        let (from, to) = (self.got as usize, (self.got + n) as usize);
        if self.got + n > self.given {
            return Err(format!(
                "received {} bytes, and the client gave {}",
                self.got + n,
                self.given
            ));
        }
        if self.io.buf(S_RX)[from..to] != message()[from..to] {
            return Err(format!("bytes {from}..{to} received are not those sent"));
        }
        self.got += n;
        Ok(())
    }

    /// A side that has ended closes its connection, as an owner would.
    fn close(&mut self, token: Token, sock: Sock) {
        self.io
            .submit(token, Op::Close { sock })
            .expect("a close fits");
    }

    /// The end of a run, judged. With no fault that changes bytes or ends
    /// the connection, both sides finish. A flip after the handshake hits
    /// a protected record, header included (it is the record's associated
    /// data), so the server, which reads the records, does not finish: it
    /// fails, or the connection ends while it waits for a record whose
    /// length was flipped. A flip during the handshake may change nothing
    /// (a plaintext record's `legacy_record_version`, which RFC 8446 says
    /// to ignore); what holds there is what every receive checks, that no
    /// byte reaches the server other than those sent.
    pub fn judge(&self) -> Result<(), String> {
        let (c, s) = (self.c, self.s);
        let fine = match (self.reset, self.flip) {
            (true, _) | (false, Some(Flip::During)) => true,
            (false, None) => c == Course::Finished && s == Course::Finished,
            (false, Some(Flip::After)) => s != Course::Finished,
        };
        if fine {
            Ok(())
        } else {
            Err(format!(
                "client {c:?}, server {s:?}, after reset {} and flip {:?}",
                self.reset, self.flip
            ))
        }
    }
}
