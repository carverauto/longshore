// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What of the client goes into a model checker's digest, and what a
//! driver may see of its connections.

use super::{Client, Conn, State};
use core::hash::{Hash, Hasher};
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::BufId;

/// Where one of the pool's connections is in its exchange, for a model
/// checker's driver.
///
/// For tests and model checkers; not covered by the crate's stability
/// promise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase {
    /// No connection.
    Closed,
    /// An old connection being closed.
    Closing,
    /// Connecting.
    Connecting,
    /// An idle connection being looked at before it is used again.
    CheckIdle,
    /// The TLS handshake.
    Handshake,
    /// Sending the request head.
    SendHead,
    /// Sending the request body.
    SendBody,
    /// Receiving the response head.
    RecvHead,
    /// Receiving the response body.
    RecvBody,
    /// Reading and dropping a body nobody gave a buffer for.
    Drain,
    /// Receiving a chunked body.
    RecvChunked,
    /// Open and unused.
    Idle,
}

impl Client {
    /// The buffers whose bytes the client writes before it reads them
    /// again: the head buffers of connections that are idle or closed. A
    /// digest of the simulator may leave them out.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn dead_buffers(&self) -> impl Iterator<Item = BufId> + '_ {
        self.conns
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c.state, State::Idle | State::Closed))
            .map(|(i, _)| self.head_buf(i))
    }

    /// Each connection's head buffer and the byte range `[from, to)` the
    /// client will read before overwriting it (`0..0` when no bytes are live).
    /// A digest of the simulator may leave every head buffer out and hash
    /// these live slices instead.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn live_buffers(&self) -> impl Iterator<Item = (BufId, u32, u32)> + '_ {
        self.conns.iter().enumerate().map(|(i, c)| {
            let (from, to) = match c.state {
                State::Closed
                | State::Idle
                | State::Closing {
                    then_connect: false,
                }
                | State::SendBody { .. } => (0, 0),
                State::Closing { then_connect: true } | State::Connecting | State::CheckIdle => {
                    (0, c.head_len)
                }
                #[cfg(feature = "tls-core")]
                State::TlsHandshake => (0, c.head_len),
                State::SendHead { off } => (off, c.head_len),
                State::RecvHead { have } => (0, have),
                State::RecvBody { .. } | State::RecvChunkedTail => (0, c.head_len),
                State::Drain { have } => {
                    let room = self.cfg.head_max() - c.head_len;
                    let end = if c.body_len <= room {
                        c.head_len + have
                    } else {
                        c.head_len
                    };
                    (0, end)
                }
                State::RecvChunked { decoded } => {
                    if c.response_buf.is_none() {
                        (0, decoded)
                    } else {
                        (0, c.head_len)
                    }
                }
            };
            (self.head_buf(i), from, to)
        })
    }

    /// Each connection's phase, and the token of the request it carries or
    /// last carried.
    ///
    /// For tests and model checkers; not covered by the crate's stability
    /// promise.
    pub fn phases(&self) -> impl Iterator<Item = (Phase, u64)> + '_ {
        self.conns.iter().map(|c| {
            let phase = match c.state {
                State::Closed => Phase::Closed,
                State::Closing { .. } => Phase::Closing,
                State::Connecting => Phase::Connecting,
                State::CheckIdle => Phase::CheckIdle,
                #[cfg(feature = "tls-core")]
                State::TlsHandshake => Phase::Handshake,
                State::SendHead { .. } => Phase::SendHead,
                State::SendBody { .. } => Phase::SendBody,
                State::RecvHead { .. } => Phase::RecvHead,
                State::RecvBody { .. } => Phase::RecvBody,
                State::Drain { .. } => Phase::Drain,
                State::RecvChunked { .. } | State::RecvChunkedTail => Phase::RecvChunked,
                State::Idle => Phase::Idle,
            };
            (phase, c.token)
        })
    }
}

/// Everything that can change what the client does next. Every field is
/// named, so that a new one cannot be left out without a decision.
impl Digest for Client {
    fn digest(&self, d: &mut Digester) {
        let Client {
            // Fixed when the client is built.
            cfg: _,
            conns,
            streams,
            #[cfg(feature = "tls-core")]
            tls,
            // Counts for the owner; the client never reads them.
            connects: _,
            idle_closed: _,
            idle_dirty: _,
            connect_failure,
            connected,
        } = self;
        #[cfg(feature = "tls-core")]
        assert!(
            tls.is_none(),
            "a TLS client has no digest: explorations are of plain clients"
        );
        for c in conns.iter() {
            digest_conn(c, d);
        }
        streams.digest(d);
        d.add(&connect_failure);
        d.add(&connected);
    }
}

/// A connection. Only fields that the current state can read before
/// overwriting go into the digest, so stale request or response data left by
/// an earlier exchange never splits or resurrects across a merge.
fn digest_conn<H: Hasher>(c: &Conn, h: &mut H) {
    let Conn {
        state,
        host_id,
        addr,
        opened_at,
        uses,
        segment,
        retired,
        token,
        started_at,
        head_len,
        body,
        response_buf,
        is_head,
        timed_out,
        sent,
        status: _,
        body_len: _,
        fields: _,
        chunked: _,
        body_base: _,
        #[cfg(feature = "tls-core")]
        name,
        #[cfg(feature = "tls-core")]
        name_len,
    } = c;
    (state, host_id, addr, opened_at, uses, segment, retired).hash(h);
    if matches!(
        state,
        State::Closed
            | State::Idle
            | State::Closing {
                then_connect: false
            }
    ) {
        return;
    }
    (
        token,
        started_at,
        head_len,
        body,
        response_buf,
        is_head,
        timed_out,
        sent,
    )
        .hash(h);
    #[cfg(feature = "tls-core")]
    (&name[..usize::from(*name_len)], name_len).hash(h);
    digest_response_fields(c, h);
}

fn digest_response_fields<H: Hasher>(c: &Conn, h: &mut H) {
    match c.state {
        State::RecvBody { .. } | State::Drain { .. } => {
            (c.status, c.body_len, c.fields).hash(h);
        }
        State::RecvChunked { .. } => {
            (c.status, c.fields, c.chunked, c.body_base).hash(h);
        }
        State::RecvChunkedTail => {
            (c.status, c.body_len, c.fields, c.chunked, c.body_base).hash(h);
        }
        State::Closed
        | State::Idle
        | State::Closing { .. }
        | State::Connecting
        | State::CheckIdle
        | State::SendHead { .. }
        | State::SendBody { .. }
        | State::RecvHead { .. } => {}
        #[cfg(feature = "tls-core")]
        State::TlsHandshake => {}
    }
}
