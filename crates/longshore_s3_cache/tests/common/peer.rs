// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A hand-driven client: it connects, sends the bytes it was given, takes
//! what comes back until it has what it expects or the connection ends,
//! and closes. It shares no code with the cache, so what it records is an
//! independent view of what the cache put on the wire.

use longshore_common::io::{BufId, Completion, Io, Op, Sock, Token};
use std::net::SocketAddr;

const K_CONNECT: u64 = 0;
const K_SEND: u64 = 1;
const K_RECV: u64 = 2;
const K_CLOSE: u64 = 3;
/// Tokens a peer takes.
pub const PEER_TOKENS: u64 = 4;

/// Where a peer is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum At {
    /// Not started.
    Idle,
    Connecting,
    Sending {
        off: u32,
    },
    Receiving,
    /// It has stopped reading, and holds its connection open.
    Stalled,
    Closing,
    Done,
}

/// How a peer's exchange ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum End {
    /// It received every byte it expected.
    Whole,
    /// The cache finished the connection first.
    Finished,
    /// The connection could not be opened, or failed: the error.
    Failed(i32),
}

/// One client connection.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Peer {
    pub sock: Sock,
    pub tx: BufId,
    /// The buffer received into: its first [`Peer::have`] bytes are what
    /// the peer received.
    pub rx: BufId,
    pub token_base: u64,
    /// Bytes to send, at the start of `tx`.
    pub request: u32,
    /// Bytes to wait for.
    pub expect: u32,
    /// Bytes after which it stops reading and keeps the connection,
    /// as a client that hangs does; `u32::MAX` for never.
    pub stall_at: u32,
    pub at: At,
    /// Bytes received, at the start of `rx`.
    pub have: u32,
    pub end: Option<End>,
}

impl Peer {
    /// A peer on `sock` that sends from `tx` and receives into `rx`, with
    /// its four tokens from `token_base`.
    pub fn new(sock: Sock, (tx, rx): (BufId, BufId), token_base: u64) -> Peer {
        Peer {
            sock,
            tx,
            rx,
            token_base,
            request: 0,
            expect: 0,
            stall_at: u32::MAX,
            at: At::Idle,
            have: 0,
            end: None,
        }
    }

    /// Connect to `addr`, send `request`, and wait for `expect` bytes.
    pub fn start<IO: Io>(&mut self, io: &mut IO, addr: SocketAddr, request: &[u8], expect: u32) {
        assert_eq!(self.at, At::Idle, "a peer runs once");
        io.buf(self.tx)[..request.len()].copy_from_slice(request);
        (self.request, self.expect) = (request.len() as u32, expect);
        self.at = At::Connecting;
        let sock = self.sock;
        self.submit(io, K_CONNECT, Op::Connect { sock, addr });
    }

    /// As [`Peer::start`], and stop reading, the connection kept, once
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

    /// What the peer received.
    pub fn received<'a, IO: Io>(&self, io: &'a mut IO) -> &'a [u8] {
        &io.buf(self.rx)[..self.have as usize]
    }

    /// The buffers a digest of the simulator may leave out: the one sent
    /// from, once sent.
    pub fn dead_buffer(&self) -> Option<BufId> {
        matches!(
            self.at,
            At::Receiving | At::Stalled | At::Closing | At::Done
        )
        .then_some(self.tx)
    }

    fn submit<IO: Io>(&self, io: &mut IO, kind: u64, op: Op) {
        io.submit(Token::new(self.token_base + kind), op)
            .expect("the rig plans room for every peer");
    }

    fn close<IO: Io>(&mut self, io: &mut IO, end: End) {
        self.end = Some(end);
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
        if self.have >= self.stall_at {
            self.at = At::Stalled;
            return;
        }
        let room = io.buf(self.rx).len() as u32 - self.have;
        let op = Op::Recv {
            sock: self.sock,
            buf: self.rx,
            off: self.have,
            len: room.min(self.expect - self.have),
        };
        self.submit(io, K_RECV, op);
    }

    /// Feed a completion. `false` if it is not this peer's.
    pub fn on_completion<IO: Io>(&mut self, io: &mut IO, c: Completion) -> bool {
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
            (At::Connecting, K_CONNECT) if result < 0 => {
                // A connect that fails leaves the slot free: nothing to close.
                (self.end, self.at) = (Some(End::Failed(result)), At::Done);
            }
            (At::Connecting, K_CONNECT) => self.send(io, 0),
            (At::Sending { .. }, K_SEND) if result <= 0 => self.close(io, End::Failed(result)),
            (At::Sending { off }, K_SEND) => {
                let off = off + result.unsigned_abs();
                if off < self.request {
                    self.send(io, off);
                } else if self.expect == 0 {
                    // It expects nothing: it leaves.
                    self.close(io, End::Whole);
                } else {
                    self.recv(io);
                }
            }
            (At::Receiving, K_RECV) if result < 0 => self.close(io, End::Failed(result)),
            (At::Receiving, K_RECV) if result == 0 => self.close(io, End::Finished),
            (At::Receiving, K_RECV)
                if self.have + result.unsigned_abs() >= io.buf(self.rx).len() as u32 =>
            {
                self.have += result.unsigned_abs();
                self.close(io, End::Whole);
            }
            (At::Receiving, K_RECV) => {
                self.have += result.unsigned_abs();
                if self.have < self.expect {
                    self.recv(io);
                } else {
                    self.close(io, End::Whole);
                }
            }
            (At::Closing, K_CLOSE) => self.at = At::Done,
            // What was in flight when the peer closed ends with the close.
            (At::Closing | At::Done, _) => {}
            (at, kind) => panic!("a peer {at:?} got a completion of kind {kind}: {result}"),
        }
        true
    }
}
