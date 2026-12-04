// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A client of the checks: it connects, sends its request, takes what
//! comes back until the cache closes the connection, and closes. It
//! shares no code with the cache, so what it receives is an independent
//! view of what the cache put on the wire. Every request it sends asks
//! the cache to close behind its answer.

use super::{fail, must};
use longshore_common::io::{BufId, Completion, Io, Op, Sock, Token};
use std::net::SocketAddr;

const K_CONNECT: u64 = 0;
const K_SEND: u64 = 1;
const K_RECV: u64 = 2;
const K_CLOSE: u64 = 3;
/// Tokens a peer takes.
pub(super) const PEER_TOKENS: u64 = 4;

/// Where a peer is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum At {
    Idle,
    Connecting,
    Sending { off: u32 },
    Receiving,
    Closing,
    Done,
}

/// One client connection.
#[derive(Clone, Copy, Debug)]
pub(super) struct Peer {
    sock: Sock,
    tx: BufId,
    rx: BufId,
    token_base: u64,
    request: u32,
    at: At,
    /// Bytes received, at the start of `rx`.
    have: u32,
    /// The error the exchange failed with, if it did.
    failed: Option<i32>,
}

impl Peer {
    /// A peer on `sock` that sends from `tx` and receives into `rx`, with
    /// its tokens from `token_base`.
    pub(super) const fn new(sock: Sock, (tx, rx): (BufId, BufId), token_base: u64) -> Peer {
        Peer {
            sock,
            tx,
            rx,
            token_base,
            request: 0,
            at: At::Idle,
            have: 0,
            failed: None,
        }
    }

    /// Connect to `addr` and send `request`, from the start: a peer is
    /// used again once it is done.
    pub(super) fn start<IO: Io>(&mut self, io: &mut IO, addr: SocketAddr, request: &[u8]) {
        if !matches!(self.at, At::Idle | At::Done) {
            fail(format_args!("a peer started while it was {:?}", self.at));
        }
        io.buf(self.tx)[..request.len()].copy_from_slice(request);
        (self.request, self.have, self.failed) = (request.len() as u32, 0, None);
        self.at = At::Connecting;
        let sock = self.sock;
        self.submit(io, K_CONNECT, Op::Connect { sock, addr });
    }

    /// Whether its exchange has ended and its socket is closed.
    pub(super) fn done(&self) -> bool {
        matches!(self.at, At::Idle | At::Done)
    }

    /// What the peer received; the error its exchange failed with if it
    /// did.
    pub(super) fn received<'a, IO: Io>(&self, io: &'a mut IO) -> Result<&'a [u8], i32> {
        match self.failed {
            Some(e) => Err(e),
            None => Ok(&io.buf(self.rx)[..self.have as usize]),
        }
    }

    fn submit<IO: Io>(&self, io: &mut IO, kind: u64, op: Op) {
        must(
            io.submit(Token::new(self.token_base + kind), op),
            "a peer's operation",
        );
    }

    fn close<IO: Io>(&mut self, io: &mut IO, failed: Option<i32>) {
        self.failed = failed;
        self.at = At::Closing;
        let sock = self.sock;
        self.submit(io, K_CLOSE, Op::Close { sock });
    }

    fn send<IO: Io>(&mut self, io: &mut IO, off: u32) {
        self.at = At::Sending { off };
        let op = Op::Send {
            sock: self.sock,
            buf: self.tx,
            off,
            len: self.request - off,
            zero_copy: false,
        };
        self.submit(io, K_SEND, op);
    }

    fn recv<IO: Io>(&mut self, io: &mut IO) {
        self.at = At::Receiving;
        let room = io.buf(self.rx).len() as u32 - self.have;
        if room == 0 {
            // More than the peer has room for: the check sees it as failed.
            return self.close(io, Some(-1));
        }
        let op = Op::Recv {
            sock: self.sock,
            buf: self.rx,
            off: self.have,
            len: room,
        };
        self.submit(io, K_RECV, op);
    }

    /// Feed a completion. `false` if it is not this peer's.
    pub(super) fn on_completion<IO: Io>(&mut self, io: &mut IO, c: Completion) -> bool {
        let Some(kind) = c
            .token()
            .get()
            .checked_sub(self.token_base)
            .filter(|k| *k < PEER_TOKENS)
        else {
            return false;
        };
        let result = c.result();
        match (self.at, kind) {
            // A connect that fails leaves the slot free: nothing to close.
            (At::Connecting, K_CONNECT) if result < 0 => {
                (self.failed, self.at) = (Some(result), At::Done);
            }
            (At::Connecting, K_CONNECT) => self.send(io, 0),
            (At::Sending { .. }, K_SEND) if result <= 0 => self.close(io, Some(result)),
            (At::Sending { off }, K_SEND) => {
                let sent = off + result.unsigned_abs();
                if sent < self.request {
                    self.send(io, sent);
                } else {
                    self.recv(io);
                }
            }
            (At::Receiving, K_RECV) if result < 0 => self.close(io, Some(result)),
            // The cache closed behind its answer, as asked.
            (At::Receiving, K_RECV) if result == 0 => self.close(io, None),
            (At::Receiving, K_RECV) => {
                self.have += result.unsigned_abs();
                self.recv(io);
            }
            (At::Closing, K_CLOSE) => self.at = At::Done,
            (at, k) => fail(format_args!(
                "a peer {at:?} got a completion of kind {k}: {result}"
            )),
        }
        true
    }
}
