// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A hand-driven TLS client: it connects, handshakes through its own
//! `longshore_stream` stream, sends the bytes it was given, opens what
//! comes back until it has what it expects or the connection ends, and
//! closes. What it records is the plaintext, to set beside what a plain
//! client received of the same request.

use super::peer::End;
use longshore_common::io::{BufId, Completion, Io, Op, Sock, Token};
use longshore_stream::{Step, Stream};
use longshore_tls::handshake::{ClientSetup, Handshake};
use std::net::SocketAddr;

const K_CONNECT: u64 = 0;
const K_SEND: u64 = 1;
const K_RECV: u64 = 2;
const K_CLOSE: u64 = 3;
/// The name the cache's certificate is for.
pub const NAME: &str = "cache.test";

/// Where a TLS client is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum At {
    Idle,
    Connecting,
    Shaking,
    Sending,
    Receiving,
    /// It has stopped reading, and holds its connection open.
    Stalled,
    Closing,
    Done,
}

/// One TLS client connection.
pub struct TlsPeer {
    pub sock: Sock,
    /// The plaintext it sends and receives.
    pub tx: BufId,
    pub rx: BufId,
    pub token_base: u64,
    pub stream: Stream,
    pub setup: ClientSetup,
    pub request: u32,
    pub expect: u32,
    pub stall_at: u32,
    pub at: At,
    pub have: u32,
    pub end: Option<End>,
}

impl TlsPeer {
    /// A client on `sock` that sends from `tx` and receives into `rx`,
    /// seals into `tls.0` and opens from `tls.1`, each `cap` bytes, with
    /// its four tokens from `token_base`, trusting what `setup` trusts.
    pub fn new(
        sock: Sock,
        (tx, rx): (BufId, BufId),
        (tls, cap): ((BufId, BufId), u32),
        token_base: u64,
        setup: ClientSetup,
    ) -> TlsPeer {
        let token = |kind| Token::new(token_base + kind);
        let stream = Stream::new(sock, token(K_SEND), token(K_RECV)).with_tls_buffers(
            tls.0,
            tls.1,
            cap,
            cap,
            u32::MAX,
        );
        TlsPeer {
            sock,
            tx,
            rx,
            token_base,
            stream,
            setup,
            request: 0,
            expect: 0,
            stall_at: u32::MAX,
            at: At::Idle,
            have: 0,
            end: None,
        }
    }

    /// Connect to `addr`, handshake, send `request`, and wait for
    /// `expect` bytes of plaintext.
    pub fn start<IO: Io>(&mut self, io: &mut IO, addr: SocketAddr, request: &[u8], expect: u32) {
        assert_eq!(self.at, At::Idle, "a client runs once");
        io.buf(self.tx)[..request.len()].copy_from_slice(request);
        (self.request, self.expect) = (request.len() as u32, expect);
        self.at = At::Connecting;
        let sock = self.sock;
        self.submit(io, K_CONNECT, Op::Connect { sock, addr });
    }

    /// As [`TlsPeer::start`], and stop reading, the connection kept, once
    /// `stall_at` bytes or more have come.
    pub fn start_stalling<IO: Io>(
        &mut self,
        io: &mut IO,
        addr: SocketAddr,
        request: &[u8],
        stall_at: u32,
    ) {
        self.stall_at = stall_at;
        self.start(io, addr, request, u32::MAX);
    }

    pub fn done(&self) -> bool {
        self.at == At::Done
    }

    /// The plaintext the client received.
    pub fn received<'a, IO: Io>(&self, io: &'a mut IO) -> &'a [u8] {
        &io.buf(self.rx)[..self.have as usize]
    }

    fn submit<IO: Io>(&self, io: &mut IO, kind: u64, op: Op) {
        io.submit(Token::new(self.token_base + kind), op)
            .expect("the rig plans room for every client");
    }

    fn close<IO: Io>(&mut self, io: &mut IO, end: End) {
        self.stream.reset();
        (self.end, self.at) = (Some(end), At::Closing);
        let sock = self.sock;
        self.submit(io, K_CLOSE, Op::Close { sock });
    }

    /// The handshake's step: on to the request once it is done.
    fn shaken<IO: Io>(&mut self, io: &mut IO, step: Step) {
        match step {
            Step::Pending => self.at = At::Shaking,
            Step::Done(0) => {
                self.at = At::Sending;
                self.stream.send(io, self.tx, 0, self.request, u32::MAX);
            }
            Step::Done(r) => self.close(io, End::Failed(r)),
            Step::Tls(_) => self.close(io, End::Failed(-1)),
        }
    }

    /// Take `n` bytes of plaintext more: close once all expected came.
    /// Whether to read on.
    fn took<IO: Io>(&mut self, io: &mut IO, step: Step) -> bool {
        match step {
            Step::Pending => false,
            Step::Done(0) => {
                self.close(io, End::Finished);
                false
            }
            Step::Done(n) if n < 0 => {
                self.close(io, End::Failed(n));
                false
            }
            Step::Done(n) => {
                self.have += n.unsigned_abs();
                if self.have >= self.expect {
                    self.close(io, End::Whole);
                    return false;
                }
                true
            }
            Step::Tls(_) => {
                self.close(io, End::Failed(-1));
                false
            }
        }
    }

    /// Read on, as long as the stream has plaintext at once.
    fn recv<IO: Io>(&mut self, io: &mut IO) {
        loop {
            self.at = At::Receiving;
            if self.have >= self.stall_at {
                self.at = At::Stalled;
                return;
            }
            let room = io.buf(self.rx).len() as u32 - self.have;
            let len = room.min(self.expect - self.have);
            let step = self.stream.recv(io, self.rx, self.have, len);
            if !self.took(io, step) {
                return;
            }
        }
    }

    /// Feed a completion. `false` if it is not this client's.
    pub fn on_completion<IO: Io>(&mut self, io: &mut IO, c: Completion) -> bool {
        let Some(kind) = c
            .token()
            .get()
            .checked_sub(self.token_base)
            .filter(|k| *k <= K_CLOSE)
        else {
            return false;
        };
        let result = c.result();
        match (self.at, kind) {
            (At::Connecting, K_CONNECT) if result < 0 => {
                (self.end, self.at) = (Some(End::Failed(result)), At::Done);
            }
            (At::Connecting, K_CONNECT) => {
                let step = match Handshake::client(&self.setup, NAME) {
                    Ok(handshake) => self.stream.start_handshake(io, handshake),
                    Err(_) => Step::Done(-1),
                };
                self.shaken(io, step);
            }
            (At::Shaking, K_SEND | K_RECV) => {
                let step = self.stream.on_handshake(io, kind == K_SEND, result);
                self.shaken(io, step);
            }
            (At::Sending, K_SEND) => match self.stream.on_send(io, result) {
                Step::Pending => {}
                Step::Done(n) if n > 0 && self.expect == 0 => self.close(io, End::Whole),
                Step::Done(n) if n > 0 => self.recv(io),
                Step::Done(n) => self.close(io, End::Failed(n)),
                Step::Tls(_) => self.close(io, End::Failed(-1)),
            },
            (At::Receiving, K_RECV) => {
                let step = self.stream.on_recv(io, result);
                if self.took(io, step) {
                    self.recv(io);
                }
            }
            (At::Closing, K_CLOSE) => self.at = At::Done,
            // What was in flight when the client closed ends with the close.
            (At::Closing | At::Done, _) => {}
            (at, kind) => panic!("a TLS client {at:?} got a completion of kind {kind}: {result}"),
        }
        true
    }
}
