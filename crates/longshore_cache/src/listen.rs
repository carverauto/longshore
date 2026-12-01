// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Listening and accepting: one accept in flight, into a slot of the
//! cache's own, and a wait after one fails.
//!
//! Not an armed accept: a backend has one range of slots for those, which
//! a `longshore_tcp` set on the same backend may hold.

use crate::cache::Cache;
use crate::conn::{Conn, State, K_ACCEPT, K_CLOSE, K_RECV};
use longshore_common::io::{Io, Op};
use std::io;
use std::net::SocketAddr;

/// The wait after an accept fails, and the longest it grows to as accepts
/// keep failing: each wait is twice the one before.
pub(crate) const ACCEPT_WAIT_NS: u64 = 1_000_000;
pub(crate) const ACCEPT_WAIT_MOST_NS: u64 = 1_000_000_000;

/// Where the listener is in its life.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Listening {
    /// Not listening yet.
    Idle,
    Open,
    /// Its close is in flight, or waits for room at the backend.
    Closing,
    Closed,
}

/// The listener, and its accept.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Listener {
    pub(crate) st: Listening,
    /// An accept is in flight, into the slot that is `Accepting`.
    pub(crate) accepting: bool,
    /// The close found no room at the backend.
    pub(crate) want_close: bool,
    /// The last accept failed: none is started before `retry_at`.
    pub(crate) failed: bool,
    /// When to accept again; 0 until the next poll says what time it is.
    pub(crate) retry_at: u64,
    /// The wait that follows the next failure.
    pub(crate) wait_ns: u64,
}

impl Listener {
    pub(crate) const IDLE: Listener = Listener {
        st: Listening::Idle,
        accepting: false,
        want_close: false,
        failed: false,
        retry_at: 0,
        wait_ns: ACCEPT_WAIT_NS,
    };

    /// Whether nothing more will come of the listener: it never listened,
    /// or its close has completed, and no accept is in flight.
    pub(crate) fn is_shut(&self) -> bool {
        matches!(self.st, Listening::Idle | Listening::Closed) && !self.accepting
    }
}

impl Cache {
    /// Listen at `addr` and start accepting. The address bound, which
    /// says the port when `addr` asks for any. Initialization-time: it may
    /// block. Refused once the cache listens already, and once it is
    /// stopping; and, as `InvalidInput`, by a cache planned for TLS that
    /// was given no certificate.
    pub fn listen<IO: Io>(&mut self, io: &mut IO, addr: SocketAddr) -> io::Result<SocketAddr> {
        if self.listener.st != Listening::Idle || self.stopping {
            return Err(io::Error::from(io::ErrorKind::AddrInUse));
        }
        if self.cfg.tls() && !self.secured() {
            // Planned for TLS and given no certificate: never in the clear.
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let bound = io.listen(self.listener_sock(), addr)?;
        self.listener.st = Listening::Open;
        self.accept(io);
        Ok(bound)
    }

    /// Whether the cache serves TLS: it was given a certificate
    /// (`Cache::with_tls`). Always false without the `tls` feature.
    #[must_use]
    pub const fn secured(&self) -> bool {
        #[cfg(feature = "tls-core")]
        {
            self.secure.is_some()
        }
        #[cfg(not(feature = "tls-core"))]
        {
            false
        }
    }

    /// Keep an accept in flight, if there should be one and a slot is
    /// free for it.
    pub(crate) fn accept<IO: Io>(&mut self, io: &mut IO) {
        let l = self.listener;
        if l.st != Listening::Open || l.accepting || l.failed {
            return;
        }
        let Some(i) = self.conns.iter().position(|c| c.state == State::Free) else {
            return;
        };
        let op = Op::Accept {
            listener: self.listener_sock(),
            sock: self.sock(i),
        };
        // With no room at the backend, the next poll tries again.
        if io
            .submit(self.token(self.conns.len(), K_ACCEPT), op)
            .is_ok()
        {
            self.conns[i].state = State::Accepting;
            self.listener.accepting = true;
        }
    }

    /// The accept in flight completed.
    pub(crate) fn on_accept<IO: Io>(&mut self, io: &mut IO, result: i32) {
        let slot = self.conns.iter().position(|c| c.state == State::Accepting);
        let (true, Some(i)) = (self.listener.accepting, slot) else {
            self.counts.stray += 1;
            return;
        };
        self.listener.accepting = false;
        if result < 0 {
            self.conns[i] = Conn::FREE;
            if self.listener.st == Listening::Open {
                // Out of descriptors, most likely: wait before the next.
                self.counts.accept_failed += 1;
                self.listener.failed = true;
            }
            return;
        }
        self.listener.wait_ns = ACCEPT_WAIT_NS;
        self.conns[i] = Conn::FRESH;
        self.counts.accepted += 1;
        if self.listener.st == Listening::Open {
            self.submit(io, i, K_RECV);
            self.accept(io);
        } else {
            // Accepted as the listener closed: not a connection to serve.
            self.close(io, i);
        }
    }

    /// The listener's part of a poll: its close if that waited for room,
    /// and its accept, at once or when the wait after a failure is over.
    pub(crate) fn poll_listener<IO: Io>(&mut self, io: &mut IO, now_ns: u64) {
        if self.listener.want_close {
            self.submit_listener_close(io);
        }
        if self.listener.failed {
            if self.listener.retry_at == 0 {
                self.listener.retry_at = now_ns.saturating_add(self.listener.wait_ns).max(1);
                self.listener.wait_ns = (self.listener.wait_ns * 2).min(ACCEPT_WAIT_MOST_NS);
            }
            if now_ns < self.listener.retry_at {
                return;
            }
            (self.listener.failed, self.listener.retry_at) = (false, 0);
        }
        self.accept(io);
    }

    /// Stop listening: close the listener, which ends its accept.
    pub(crate) fn close_listener<IO: Io>(&mut self, io: &mut IO) {
        if self.listener.st != Listening::Open {
            return;
        }
        self.listener.st = Listening::Closing;
        self.submit_listener_close(io);
    }

    fn submit_listener_close<IO: Io>(&mut self, io: &mut IO) {
        let op = Op::Close {
            sock: self.listener_sock(),
        };
        let token = self.token(self.conns.len(), K_CLOSE);
        self.listener.want_close = io.submit(token, op).is_err();
    }

    /// The listener's close completed.
    pub(crate) fn on_listener_closed(&mut self) {
        if self.listener.st == Listening::Closing && !self.listener.want_close {
            self.listener.st = Listening::Closed;
        } else {
            self.counts.stray += 1;
        }
    }
}
