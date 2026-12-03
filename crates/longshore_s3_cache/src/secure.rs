// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! TLS: a cache given a certificate serves every connection over TLS 1.3
//! through `longshore_stream`. Only with the `tls` feature.
//!
//! A connection's life is the one it has in the clear (`serve`, `body`,
//! `write`); only its operations go through its stream. The first receive
//! of a connection starts the handshake, and stands for it until it is
//! done: the head's bound runs over both. A receive then opens records
//! into the buffer it names, the connection's receive buffer for a head
//! and the call's chunk for a body, where they are parsed and stored as
//! in the clear. A send seals what it names, a head from the answer
//! buffer or a piece of a body or a listing's document from its chunk,
//! into the connection's TLS send buffer, and sends it from there.
//!
//! That seal is the one copy on the serving path: a piece's send is not
//! zero-copy, it completes once every record of it is on the wire, and
//! the piece holds its chunk until then. The pieces of a body go one
//! after another.
//!
//! Each of the cache's operations stays one bit of the connection's
//! operations in flight from its submission to its completion, whatever
//! the stream does in between: the stream's own go by the connection's
//! send and receive tokens, and each completion of one is taken for the
//! operation of the cache it serves. A receive the stream answers at
//! once, from bytes it holds already, is handed over before the call
//! that submitted it returns ([`Cache::hand_over`]), never from inside
//! it, so that a client cannot make the cache recurse.
//!
//! A connection's operations stay within its plan: its stream has one
//! send or one receive in flight, and its close.

use crate::cache::Cache;
use crate::conn::{bit, State, K_RECV, K_SEND};
use crate::sizes::TLS_BUFFER_DEFAULT;
use crate::ConfigError;
use longshore_common::io::{BufId, Busy, Io, Op, ECONNRESET};
use longshore_stream::{Step, Stream, TlsError};
use longshore_tls::handshake::{Handshake, ServerSetup};
use longshore_tls::record::{FRAGMENT_MAX, OVERHEAD};

// The smallest TLS buffer the plan takes is one a stream accepts.
const _: () = assert!(crate::sizes::TLS_BUFFER_MIN as usize >= 2 * (FRAGMENT_MAX + OVERHEAD + 256));

/// Where a connection's TLS is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Phase {
    /// No handshake yet: the connection's first receive starts it.
    Fresh,
    /// Its handshake is under way, for the head's first receive.
    Shaking,
    /// Its keys are in place.
    Open,
}

/// A connection's TLS, beside its stream.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Side {
    pub(crate) phase: Phase,
    /// The cache's operations the stream's send and its receive serve.
    pub(crate) send_as: u64,
    pub(crate) recv_as: u64,
    /// What the stream answered a receive with at once, to hand over.
    pub(crate) ready: Option<i32>,
}

impl Side {
    pub(crate) const FRESH: Side = Side {
        phase: Phase::Fresh,
        send_as: K_SEND,
        recv_as: K_RECV,
        ready: None,
    };
}

/// The cache's TLS: its certificate, and a stream a connection.
pub(crate) struct Secure {
    pub(crate) setup: ServerSetup,
    pub(crate) streams: Box<[Stream]>,
    pub(crate) sides: Box<[Side]>,
    /// Connections with a receive's result to hand over.
    pub(crate) ready: u32,
}

impl Secure {
    /// Keep `result` for the receive of connection `i`, to hand over.
    fn hold(&mut self, i: usize, result: i32) {
        if self.sides[i].ready.replace(result).is_none() {
            self.ready += 1;
        }
    }

    /// The next receive's result to hand over: its connection and the
    /// cache's operation it is.
    fn next_ready(&mut self) -> Option<(usize, u64, i32)> {
        if self.ready == 0 {
            return None;
        }
        let i = self.sides.iter().position(|s| s.ready.is_some())?;
        let result = self.sides[i].ready.take()?;
        self.ready -= 1;
        Some((i, self.sides[i].recv_as, result))
    }

    /// Receive into `len` bytes of `buf` at `off` on connection `i`:
    /// its handshake first, if it has had none.
    fn recv<IO: Io>(&mut self, io: &mut IO, i: usize, (buf, off, len): (BufId, u32, u32)) -> Step {
        match self.sides[i].phase {
            Phase::Fresh => {
                let Ok(handshake) = Handshake::server(&self.setup) else {
                    return Step::Tls(TlsError::Setup);
                };
                let side = &mut self.sides[i];
                // The handshake's sends stand for the receive too.
                (side.phase, side.send_as) = (Phase::Shaking, side.recv_as);
                match self.streams[i].start_handshake(io, handshake) {
                    Step::Done(0) => {
                        self.sides[i].phase = Phase::Open;
                        self.streams[i].recv(io, buf, off, len)
                    }
                    step @ (Step::Pending | Step::Done(_) | Step::Tls(_)) => step,
                }
            }
            // The handshake's operation stands for it already.
            Phase::Shaking => Step::Pending,
            Phase::Open => self.streams[i].recv(io, buf, off, len),
        }
    }
}

impl Cache {
    /// Serve TLS 1.3 to every client with `setup`'s certificate and key,
    /// on the TLS buffers the plan made ([`crate::CacheSizes::with_tls`]).
    /// Refused ([`ConfigError::Tls`]) if it made none.
    ///
    /// A body sent over TLS is sealed from its chunk into the
    /// connection's TLS send buffer, and sent from there: the one copy on
    /// the serving path. A body received is opened into its chunk.
    pub fn with_tls(mut self, setup: ServerSetup) -> Result<Cache, ConfigError> {
        let (first, size) = (self.cfg.tls_first, self.cfg.tls_size);
        if size == 0 {
            return Err(ConfigError::Tls);
        }
        let stream = |i: usize| {
            let at = first + 2 * i as u32;
            let (tx, rx) = (BufId::new(at), BufId::new(at + 1));
            let tokens = (self.token(i, K_SEND), self.token(i, K_RECV));
            // Nothing sealed is sent zero-copy: the buffer is sealed into
            // again as soon as it has gone.
            Stream::new(self.sock(i), tokens.0, tokens.1).with_tls_buffers(
                tx,
                rx,
                size,
                TLS_BUFFER_DEFAULT,
                u32::MAX,
            )
        };
        let conns = self.conns.len();
        self.secure = Some(Secure {
            setup,
            streams: (0..conns).map(stream).collect(),
            sides: vec![Side::FRESH; conns].into_boxed_slice(),
            ready: 0,
        });
        Ok(self)
    }

    /// Submit operation `kind` of connection `i`, `op`, through its
    /// stream: a receive or a send as the stream does it, a close as it
    /// is, the stream let go of first.
    pub(crate) fn put_secure<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        kind: u64,
        op: Op,
    ) -> Result<(), Busy> {
        let token = self.token(i, kind);
        let Some(s) = self.secure.as_mut() else {
            return io.submit(token, op);
        };
        if let Op::Close { .. } = op {
            s.streams[i].reset();
            // A receive answered at once ends with the close, unanswered.
            if s.sides[i].ready.take().is_some() {
                s.ready -= 1;
                self.conns[i].flying &= !bit(s.sides[i].recv_as);
            }
            // What the stream has in flight ends as the operation it serves.
            s.sides[i].phase = Phase::Fresh;
            return io.submit(token, op);
        }
        let step = if let Op::Recv { buf, off, len, .. } = op {
            s.sides[i].recv_as = kind;
            s.recv(io, i, (buf, off, len))
        } else if let Op::Send { buf, off, len, .. } | Op::SendZc { buf, off, len, .. } = op {
            s.sides[i].send_as = kind;
            s.streams[i].send(io, buf, off, len, u32::MAX);
            Step::Pending
        } else {
            return io.submit(token, op);
        };
        match step {
            Step::Pending => {}
            Step::Done(result) => s.hold(i, result),
            Step::Tls(_) => {
                self.counts.tls_failed += 1;
                s.hold(i, -ECONNRESET);
            }
        }
        Ok(())
    }

    /// A completion of the stream of connection `i`: of its send if
    /// `kind` is [`K_SEND`], of its receive if not. What it ends of the
    /// cache's operation it serves goes on as that operation's
    /// completion.
    pub(crate) fn on_stream<IO: Io>(&mut self, io: &mut IO, i: usize, kind: u64, result: i32) {
        let Some(s) = self.secure.as_mut() else {
            return;
        };
        let (side, send) = (s.sides[i], kind == K_SEND);
        let op = if send { side.send_as } else { side.recv_as };
        if self.conns[i].state == State::Closing || side.phase == Phase::Fresh {
            // The stream was let go of at the close: what it had in
            // flight just ends.
            return self.on_op(io, i, op, result, false);
        }
        let stream = &mut s.streams[i];
        let step = match side.phase {
            Phase::Shaking => stream.on_handshake(io, send, result),
            Phase::Open | Phase::Fresh if send => stream.on_send(io, result),
            Phase::Open | Phase::Fresh => stream.on_recv(io, result),
        };
        let shaking = side.phase == Phase::Shaking;
        match step {
            // Bytes moved: an answer or a body that moves is not stuck.
            // The head's bound runs from its start whatever moves.
            Step::Pending => {
                if result > 0 && !matches!(self.conns[i].state, State::Head { .. }) {
                    self.conns[i].since = 0;
                }
            }
            Step::Done(0) if shaking => {
                s.sides[i].phase = Phase::Open;
                self.counts.handshakes += 1;
                // The head's first receive, which the handshake stood for.
                self.submit(io, i, K_RECV);
            }
            Step::Done(done) => {
                self.counts.tls_failed += u64::from(shaking);
                self.on_op(io, i, op, done, false);
            }
            Step::Tls(_) => {
                self.counts.tls_failed += 1;
                self.on_op(io, i, op, -ECONNRESET, false);
            }
        }
    }

    /// Hand over every receive the streams answered at once, as its
    /// completion; what that starts may answer more.
    pub(crate) fn hand_over<IO: Io>(&mut self, io: &mut IO) {
        while let Some((i, kind, result)) = self.secure.as_mut().and_then(Secure::next_ready) {
            self.on_op(io, i, kind, result, false);
        }
    }

    /// What is wrong with the connections' TLS, if anything: a result not
    /// handed over, or a phase the connection's state does not allow.
    pub(crate) fn tls_broken(&self) -> Option<&'static str> {
        let s = self.secure.as_ref()?;
        if s.ready != 0 || s.sides.iter().any(|d| d.ready.is_some()) {
            return Some(TLS_READY);
        }
        let fits = |(c, d): (&crate::conn::Conn, &Side)| match c.state {
            // In the clear, from another core of the node: no stream.
            _ if c.clear => d.phase == Phase::Fresh,
            State::Free | State::Accepting | State::Closing => d.phase == Phase::Fresh,
            State::Head { have } => {
                d.phase == Phase::Open || (have == 0 && d.phase == Phase::Shaking)
            }
            State::Sight(_)
            | State::Wait
            | State::Answer { .. }
            | State::Body
            | State::Chunk { .. }
            | State::Inbound { .. }
            | State::Hop
            | State::Relay
            | State::Doc { .. } => d.phase == Phase::Open,
        };
        (!self.conns.iter().zip(s.sides.iter()).all(fits)).then_some(TLS_PHASE)
    }
}

pub(crate) const TLS_READY: &str = "a receive the stream answered was not handed over";
pub(crate) const TLS_PHASE: &str = "a connection's TLS and its state disagree";
