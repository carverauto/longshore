// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Listening and accepting: one accept in flight a listener, into a slot
//! of the cache's own, and a wait after one fails.
//!
//! A cache listens at an address. A shard of a cluster listens there, on
//! its own port, where clients that know the map reach it; on the node's
//! shared port too, beside the node's other cores (`SO_REUSEPORT`, the
//! kernel spreading connections across them); and on a Unix-domain socket
//! of its own, where the node's other cores relay the requests for the
//! keys it owns (`hop`). What comes in there is in the clear, whether or
//! not the cache serves TLS: it never left the node.
//!
//! Not an armed accept: a backend has one range of slots for those, which
//! a `longshore_tcp` set on the same backend may hold.

use crate::cache::Cache;
use crate::conn::{Conn, State, K_ACCEPT, K_CLOSE, K_RECV};
use longshore_common::io::{Io, ListenOpts, Op, Sock};
use std::io;
use std::net::SocketAddr;

/// The Unix-domain listener's accept, among the listener slot's kinds.
pub(crate) const K_ACCEPT_UNIX: u64 = 5;
/// The Unix-domain listener's close.
pub(crate) const K_CLOSE_UNIX: u64 = 6;
/// The shared port's accept, and its close.
pub(crate) const K_ACCEPT_SHARED: u64 = 7;
pub(crate) const K_CLOSE_SHARED: u64 = 8;

/// Which of the cache's listeners.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) enum Which {
    /// At the address the cache was given: a shard's own port.
    Tcp = 0,
    /// The shard's own Unix-domain socket.
    Unix = 1,
    /// The port the node's cores share.
    Shared = 2,
}

impl Which {
    pub(crate) const ALL: [Which; 3] = [Which::Tcp, Which::Unix, Which::Shared];

    /// The kinds of its accept and of its close.
    const fn kinds(self) -> (u64, u64) {
        match self {
            Which::Tcp => (K_ACCEPT, K_CLOSE),
            Which::Unix => (K_ACCEPT_UNIX, K_CLOSE_UNIX),
            Which::Shared => (K_ACCEPT_SHARED, K_CLOSE_SHARED),
        }
    }
}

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
    /// The slot the accept in flight is into.
    pub(crate) slot: u32,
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
        slot: 0,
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
        if self.listeners[0].st != Listening::Idle || self.stopping {
            return Err(io::Error::from(io::ErrorKind::AddrInUse));
        }
        if self.cfg.tls() && !self.secured() {
            // Planned for TLS and given no certificate: never in the clear.
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let bound = io.listen(self.listener_sock(Which::Tcp), addr)?;
        self.listeners[0].st = Listening::Open;
        self.accept(io);
        Ok(bound)
    }

    /// Listen also on the Unix-domain socket at `path`, where the node's
    /// other cores relay the requests for the keys this one owns: in the
    /// clear, whether or not the cache serves TLS. Initialization-time.
    /// Refused, as `Unsupported`, by a cache not planned as a shard
    /// (`CacheSizes::with_shards`); and once it listens there already or
    /// is stopping.
    pub fn listen_unix<IO: Io>(&mut self, io: &mut IO, path: &str) -> io::Result<()> {
        if !self.cfg.sizes.shards {
            return Err(io::Error::from(io::ErrorKind::Unsupported));
        }
        if self.listeners[1].st != Listening::Idle || self.stopping {
            return Err(io::Error::from(io::ErrorKind::AddrInUse));
        }
        io.listen_unix(self.listener_sock(Which::Unix), path)?;
        self.listeners[1].st = Listening::Open;
        self.accept(io);
        Ok(())
    }

    /// Listen also on the port the node's cores share, `addr`, beside
    /// them (`SO_REUSEPORT`): the kernel spreads the connections across
    /// the cores that listen there. The address bound. Initialization-time.
    /// Refused as [`Cache::listen_unix`] is, and, as `InvalidInput`, by a
    /// cache planned for TLS that was given no certificate.
    pub fn listen_shared<IO: Io>(
        &mut self,
        io: &mut IO,
        addr: SocketAddr,
    ) -> io::Result<SocketAddr> {
        if !self.cfg.sizes.shards {
            return Err(io::Error::from(io::ErrorKind::Unsupported));
        }
        if self.listeners[2].st != Listening::Idle || self.stopping {
            return Err(io::Error::from(io::ErrorKind::AddrInUse));
        }
        if self.cfg.tls() && !self.secured() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let opts = ListenOpts::DEFAULT.with_reuse_port(true);
        let bound = io.listen_with(self.listener_sock(Which::Shared), addr, opts)?;
        self.listeners[2].st = Listening::Open;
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

    /// The socket of listener `which`.
    pub(crate) fn listener_sock(&self, which: Which) -> Sock {
        match which {
            Which::Tcp => Sock::new(self.cfg.sock_base),
            Which::Unix => Sock::new(self.cfg.hop_base + self.conns.len() as u32),
            Which::Shared => Sock::new(self.cfg.hop_base + self.conns.len() as u32 + 1),
        }
    }

    /// Keep an accept in flight on each listener that should have one,
    /// while a slot is free for it.
    pub(crate) fn accept<IO: Io>(&mut self, io: &mut IO) {
        for which in Which::ALL {
            self.accept_on(io, which);
        }
    }

    fn accept_on<IO: Io>(&mut self, io: &mut IO, which: Which) {
        let l = self.listeners[which as usize];
        if l.st != Listening::Open || l.accepting || l.failed {
            return;
        }
        let Some(i) = self.conns.iter().position(|c| c.state == State::Free) else {
            return;
        };
        let op = Op::Accept {
            listener: self.listener_sock(which),
            sock: self.sock(i),
        };
        // With no room at the backend, the next poll tries again.
        let token = self.token(self.conns.len(), which.kinds().0);
        if io.submit(token, op).is_ok() {
            self.conns[i].state = State::Accepting;
            let held = &mut self.listeners[which as usize];
            (held.accepting, held.slot) = (true, i as u32);
        }
    }

    /// The accept in flight on listener `which` completed.
    pub(crate) fn on_accept<IO: Io>(&mut self, io: &mut IO, which: Which, result: i32) {
        let l = self.listeners[which as usize];
        let i = l.slot as usize;
        let accepting = self
            .conns
            .get(i)
            .is_some_and(|c| c.state == State::Accepting);
        if !l.accepting || !accepting {
            self.counts.stray += 1;
            return;
        }
        self.listeners[which as usize].accepting = false;
        if result < 0 {
            self.conns[i] = Conn::FREE;
            if l.st == Listening::Open {
                // Out of descriptors, most likely: wait before the next.
                self.counts.accept_failed += 1;
                self.listeners[which as usize].failed = true;
            }
            return;
        }
        self.listeners[which as usize].wait_ns = ACCEPT_WAIT_NS;
        self.conns[i] = Conn {
            clear: which == Which::Unix,
            ..Conn::FRESH
        };
        self.counts.accepted += 1;
        if l.st == Listening::Open {
            self.submit(io, i, K_RECV);
            self.accept(io);
        } else {
            // Accepted as the listener closed: not a connection to serve.
            self.close(io, i);
        }
    }

    /// The listeners' part of a poll: a close that waited for room, and
    /// the accept, at once or when the wait after a failure is over.
    pub(crate) fn poll_listener<IO: Io>(&mut self, io: &mut IO, now_ns: u64) {
        for which in Which::ALL {
            if self.listeners[which as usize].want_close {
                self.submit_listener_close(io, which);
            }
            let l = &mut self.listeners[which as usize];
            if l.failed {
                if l.retry_at == 0 {
                    l.retry_at = now_ns.saturating_add(l.wait_ns).max(1);
                    l.wait_ns = (l.wait_ns * 2).min(ACCEPT_WAIT_MOST_NS);
                }
                if now_ns < l.retry_at {
                    continue;
                }
                (l.failed, l.retry_at) = (false, 0);
            }
            self.accept_on(io, which);
        }
    }

    /// Stop listening: close the listeners, which ends their accepts.
    pub(crate) fn close_listener<IO: Io>(&mut self, io: &mut IO) {
        for which in Which::ALL {
            if self.listeners[which as usize].st == Listening::Open {
                self.listeners[which as usize].st = Listening::Closing;
                self.submit_listener_close(io, which);
            }
        }
    }

    fn submit_listener_close<IO: Io>(&mut self, io: &mut IO, which: Which) {
        let op = Op::Close {
            sock: self.listener_sock(which),
        };
        let token = self.token(self.conns.len(), which.kinds().1);
        self.listeners[which as usize].want_close = io.submit(token, op).is_err();
    }

    /// The close of listener `which` completed.
    pub(crate) fn on_listener_closed(&mut self, which: Which) {
        let l = &mut self.listeners[which as usize];
        if l.st == Listening::Closing && !l.want_close {
            l.st = Listening::Closed;
        } else {
            self.counts.stray += 1;
        }
    }

    /// Whether nothing more will come of either listener.
    pub(crate) fn listeners_shut(&self) -> bool {
        self.listeners.iter().all(Listener::is_shut)
    }
}
