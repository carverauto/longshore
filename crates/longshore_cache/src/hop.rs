// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A request relayed to the shard that owns its key.
//!
//! A shard of a cluster serves the keys it owns. A request for one another
//! shard owns is sent to that shard as the client sent it, head and body,
//! its signature still the client's, and the owner's answer is passed to
//! the client as the owner gave it: over a Unix-domain socket to another
//! core of the same node, over TCP to another node. Any S3 client reads
//! through any shard correctly, and a block is cached at its owner only.
//!
//! One exchange a connection at a time, one operation at a time: the
//! owner is connected to; the head and what came of the body with it are
//! sent; the rest of the body is received from the client a block at a
//! time into a chunk and sent on; the owner's head is received into the
//! answer buffer, and sent to the client with what came of its body; the
//! rest of the body goes through the chunk a block at a time; and the
//! socket to the owner is closed. A client waiting for `100 Continue` is
//! told the owner's, once the owner said it: one the owner refuses on its
//! head is refused before it sent any of its body.
//!
//! The request goes on marked (`x-longshore-hop`): the shard it reaches
//! serves it, whoever it thinks owns its key, so that no request goes
//! round while two nodes' maps differ; and one that the shard does not own
//! by its own map is read without being kept (`uncached`), so that no
//! copy is held where the owner's writes do not reach it.
//!
//! An owner that cannot be reached is answered 503, which clients retry,
//! within the connection's bound. Once anything of the owner's answer went
//! to the client, or the client's body was being read, a failure closes
//! the connection. What a relay that failed has in flight ends with the
//! close of its socket, and its chunk is let go of only once nothing is
//! received into it or sent from it.

use crate::cache::Cache;
use crate::conn::{bit, State};
use crate::refusal::Refusal;
use crate::write::Ask;
use longshore_common::io::extents::Extent;
use longshore_common::io::{Io, Sock};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

/// The connect and the close of the socket to the owner.
pub(crate) const K_HOP_OPEN: u64 = 5;
/// A send to the owner.
pub(crate) const K_HOP_SEND: u64 = 6;
/// A receive from the owner.
pub(crate) const K_HOP_RECV: u64 = 7;

/// The kinds of the operations on the socket to the owner.
const PEER_KINDS: [u64; 3] = [K_HOP_OPEN, K_HOP_SEND, K_HOP_RECV];
pub(crate) const PEER_BITS: u32 = bit(K_HOP_OPEN) | bit(K_HOP_SEND) | bit(K_HOP_RECV);

/// The longest path of a shard's Unix-domain socket.
pub(crate) const PATH_MOST: usize = 107;

/// Where a request for a key is served.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Route {
    /// Here: the cache is no shard, its map is empty, or it owns the key.
    Here,
    /// At the shard that owns it.
    There(Peer),
    /// At a shard whose address is not known.
    Nowhere,
}

/// Where the owner is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Peer {
    /// Another node, at this address.
    Tcp(SocketAddr),
    /// Another core of this node.
    Unix(u16),
}

/// How far a relay to the owner is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Phase {
    /// Connecting to the owner.
    Open,
    /// Sending the head, marked as relayed, from `off` of the answer
    /// buffer.
    PushHead { off: u32 },
    /// Sending what came of the body with the head, from `off` of it.
    PushEarly { off: u32 },
    /// Telling the client, which waits for it, the owner's `100 Continue`,
    /// `len` bytes at the start of the answer buffer.
    Tell { off: u32, len: u32 },
    /// Receiving a block of the body from the client into the chunk.
    PullBody { have: u32 },
    /// Sending it on to the owner from `off`.
    PushBody { off: u32, len: u32 },
    /// Receiving the owner's head into the answer buffer.
    PullHead { have: u32 },
    /// Sending the head, and what came of the body with it, to the client.
    PassHead { off: u32, len: u32 },
    /// Receiving a block of the answer's body from the owner.
    PullAnswer,
    /// Sending it to the client from `off`.
    PassAnswer { off: u32, len: u32 },
    /// Closing the socket to the owner, by the operation of kind `shut`:
    /// the exchange is over, or failed.
    Shut,
}

/// A connection's relay to the owner of its request's key.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Hop {
    pub(crate) phase: Phase,
    pub(crate) peer: Peer,
    /// The chunk the bodies go through.
    pub(crate) chunk: Option<Extent>,
    /// What of the request's body is still to send, after what came with
    /// its head.
    body_left: u64,
    /// The head as it goes on, marked: its length in the answer buffer.
    head: u32,
    /// Where what came of the body with the head is in the receive
    /// buffer, and its length.
    early: (u32, u32),
    /// What of the answer's body is still to pass on.
    answer_left: u64,
    /// The answer's status, once its head came.
    pub(crate) status: u16,
    /// The socket to the owner is open.
    pub(crate) open: bool,
    /// The client waits for `100 Continue` before it sends its body.
    tell: bool,
    /// The relay failed, or is over: what is left of it is the close of
    /// its socket, the end of what it has in flight, and its chunk.
    failed: bool,
    /// Its chunk is under a client's receive or send still in flight.
    lent: bool,
    /// The kind of the close of its socket.
    shut: u8,
    /// That close found no room at the backend: tried again at a poll.
    wanting: bool,
}

/// The line a relayed request goes on with: the shard it reaches serves
/// it, whoever it thinks owns its key, so that no request is relayed
/// twice while two nodes' maps differ. No signature covers it.
pub(crate) const MARK: &[u8] = b"x-longshore-hop: 1\r\n";

impl Hop {
    /// It failed, or is over: what is left of it winds down.
    pub(crate) const fn over(&self) -> bool {
        self.failed
    }

    /// The close of its socket found no room at the backend.
    pub(crate) const fn wanting(&self) -> bool {
        self.wanting
    }
}

impl Cache {
    /// The socket connection `i` relays to owners through.
    pub(crate) fn hop_sock(&self, i: usize) -> Sock {
        Sock::new(self.cfg.hop_base + i as u32)
    }

    /// Where the key `key` of origin `origin` is served.
    pub(crate) fn route(&self, origin: u16, key: &[u8]) -> Route {
        let Some(j) = self.cluster.as_ref() else {
            return Route::Here;
        };
        let Some(bucket) = self.buckets.get(usize::from(origin)) else {
            return Route::Here;
        };
        let owner = match j.map.owner(bucket, key) {
            Some(owner) if !key.is_empty() => owner,
            // No map yet, or a call on a bucket: served here.
            _ => return Route::Here,
        };
        let Some(node) = j.map.node(owner.node) else {
            return Route::Nowhere;
        };
        let port = node.ports().get(usize::from(owner.core)).copied();
        // What a client sent over TLS never leaves the node in the clear;
        // relays between nodes do not speak TLS yet.
        let tcp = !self.secured();
        if node.name() != j.own.name() {
            if !tcp {
                return Route::Nowhere;
            }
            return match (node.addr(), port) {
                (Some(addr), Some(port)) => Route::There(Peer::Tcp(SocketAddr::new(addr, port))),
                _ => Route::Nowhere,
            };
        }
        if owner.core == j.core {
            return Route::Here;
        }
        if j.unix_dir().is_some() {
            return Route::There(Peer::Unix(owner.core));
        }
        // Another core of this node, with no directory of sockets given:
        // its own port, here.
        match port {
            Some(port) if tcp => {
                let here = node.addr().unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
                Route::There(Peer::Tcp(SocketAddr::new(here, port)))
            }
            Some(_) | None => Route::Nowhere,
        }
    }

    /// Relay the request of `i`, which `ask` describes, to `peer`.
    pub(crate) fn hop<IO: Io>(&mut self, io: &mut IO, i: usize, peer: Peer, ask: Ask) {
        let close = self.conns[i].close_after;
        if ask.chunked {
            // As S3 answers a body of no declared length.
            return self.refuse(io, i, Refusal::LengthRequired, (true, false));
        }
        // What is left of a relay before, still closing.
        if self.hops[i].is_some() {
            return self.refuse(io, i, Refusal::Busy, (close, false));
        }
        let body = ask.length.unwrap_or(0);
        let Some(chunk) = self.store.take(&mut self.x) else {
            return self.refuse(io, i, Refusal::Busy, (close, false));
        };
        // The head goes on marked, the line before its end.
        let head_len = ask.head_len as usize;
        let marked = head_len + MARK.len();
        if marked > self.cfg.head_max as usize || head_len < 4 {
            let _: bool = self.store.release(&mut self.x, chunk);
            return self.refuse(io, i, Refusal::Bad, (true, false));
        }
        {
            let (rx, tx) = io.buf_pair(self.rx(i), self.tx(i));
            tx[..head_len - 2].copy_from_slice(&rx[..head_len - 2]);
            tx[head_len - 2..marked - 2].copy_from_slice(MARK);
            tx[marked - 2..marked].copy_from_slice(b"\r\n");
        }
        // What came of the body with the head goes after it; what came
        // after the body is the next request.
        let came = ask.have - ask.head_len;
        let early = u64::from(came).min(body) as u32;
        self.hops[i] = Some(Hop {
            phase: Phase::Open,
            peer,
            chunk: Some(chunk),
            body_left: body - u64::from(early),
            head: marked as u32,
            early: (ask.head_len, early),
            answer_left: 0,
            status: 0,
            open: false,
            // Told the owner's once the owner said it.
            tell: ask.expect && early == 0 && body > 0,
            failed: false,
            lent: false,
            shut: K_HOP_OPEN as u8,
            wanting: false,
        });
        let c = &mut self.conns[i];
        // The whole body is read: the connection may serve another.
        (c.head_len, c.ahead, c.close_after) = (ask.head_len + early, came - early, ask.close);
        (c.state, c.since) = (State::Hop, 0);
        self.counts.hopped += 1;
        self.hop_submit(io, i, K_HOP_OPEN);
    }
}

/// Whether operation `kind` of a connection is one on its socket to the
/// owner of a key.
pub(crate) const fn peer_kind(kind: u64) -> bool {
    matches!(kind, K_HOP_OPEN | K_HOP_SEND | K_HOP_RECV)
}

/// The name of core `core`'s socket in the directory of a node's sockets:
/// `longshore-<core>.sock`.
pub fn shard_socket_name(core: u16, out: &mut [u8; 32]) -> &[u8] {
    let mut digits = [0u8; 5];
    let mut n = core;
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let parts: [&[u8]; 3] = [b"longshore-", &digits[at..], b".sock"];
    let mut len = 0;
    for part in parts {
        out[len..len + part.len()].copy_from_slice(part);
        len += part.len();
    }
    &out[..len]
}

#[path = "hop_end.rs"]
mod end;
#[path = "hop_ops.rs"]
mod ops;
#[cfg(test)]
#[path = "hop_tests.rs"]
mod tests;
