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
                State::SendBody { .. } | State::SendWait => Phase::SendBody,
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

/// A connection. One that is idle or closed carries no request: what its
/// last request left (token, times, lengths, status, fields, decoder) is
/// written again before it is read, when the next request starts and its
/// response comes, so only the connection itself goes in.
fn digest_conn<H: Hasher>(c: &Conn, h: &mut H) {
    if !matches!(c.state, State::Idle | State::Closed) {
        c.hash(h);
        return;
    }
    let Conn {
        state,
        host_id,
        addr,
        opened_at,
        uses,
        segment,
        retired,
        // The request's, written by `start` and by its response.
        token: _,
        started_at: _,
        head_len: _,
        body: _,
        // The pieces of a body that arrives in pieces are the caller's.
        fed: _,
        response_buf: _,
        is_head: _,
        timed_out: _,
        sent: _,
        status: _,
        body_len: _,
        fields: _,
        chunked: _,
        body_base: _,
        #[cfg(feature = "tls-core")]
            name: _,
        #[cfg(feature = "tls-core")]
            name_len: _,
    } = c;
    (state, host_id, addr, opened_at, uses, segment, retired).hash(h);
}
