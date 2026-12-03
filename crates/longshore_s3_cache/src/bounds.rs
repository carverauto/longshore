// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The connections' part of a poll: the bounds on slow clients, what
//! waited for room at the backend or for a block, and the cache's timer.
//!
//! A head must arrive whole within the head's bound from when the cache
//! began to read it, a body must not go longer than the head's bound
//! without a byte, and a send of an answer must complete within the
//! answer's bound; past any the connection is closed and all it held let
//! go of. Both are on the time `poll` is given: a bound starts at
//! the first poll that sees it running, so it is late by a turn at
//! most. A request that waits for the origin or the disk is under no
//! bound of the client's: the fills and the store bound their own.
//!
//! A request short of a chunk of the store waits for one under the
//! answer's bound: a read whose first piece looks for one before its
//! head is out, and a call whose body has nowhere to land. A chunk frees
//! as soon as a write of a victim to disk ends; past the bound, as when
//! none can free, the request is refused `503 SlowDown`.
//!
//! The timer keeps the loop turning while anything is timed: an open
//! connection, a fetch, an operation of an origin's store, an accept
//! that waits to be tried again, an upload whose parts are kept.

use crate::cache::{Cache, Told};
use crate::conn::{bit, At, State, Want, K_CLOSE, K_RECV, K_SEND, K_TIMER, PART_BITS};
use crate::refusal::Refusal;
use longshore_common::io::{Io, Op};

impl Cache {
    /// Look at each connection: close it past its bound, submit what
    /// waited for room, look again for the blocks its pieces wait for,
    /// and send what may go.
    pub(crate) fn poll_conns<IO: Io>(&mut self, io: &mut IO, now_ns: u64) {
        for i in 0..self.conns.len() {
            if self.past_bound(i, now_ns) {
                self.counts.timed_out += 1;
                self.time_out(io, i);
                continue;
            }
            match self.conns[i].want {
                Want::Nothing => {}
                Want::Recv => self.submit(io, i, K_RECV),
                Want::Send => self.submit(io, i, K_SEND),
                Want::Hop(kind) => self.submit(io, i, u64::from(kind)),
                Want::Close => self.submit(io, i, K_CLOSE),
            }
            // The close of a relay's socket that found no room.
            if self.hops[i].is_some_and(|h| h.wanting()) {
                self.hop_wind_down(io, i);
            }
            if let State::Chunk { have } = self.conns[i].state {
                self.read_head(io, i, have);
                continue;
            }
            if !matches!(
                self.conns[i].state,
                State::Wait | State::Answer { .. } | State::Body
            ) {
                continue;
            }
            let (base, w) = self.window(i);
            let mut going = true;
            for j in 0..w {
                if self.parts[base + j].at == At::Due && !self.look_part(io, (i, j), true) {
                    going = false;
                    break;
                }
            }
            if going {
                self.pump(io, i);
            }
        }
    }

    /// Connection `i` ran past its bound: a request short of a chunk,
    /// which has sent nothing of its answer, is refused; any other is
    /// closed.
    fn time_out<IO: Io>(&mut self, io: &mut IO, i: usize) {
        match self.conns[i].state {
            State::Wait => self.fail(io, i, Refusal::Busy),
            // An owner that does not answer in time: as one not reached.
            State::Hop => self.hop_timed_out(io, i),
            // Its body is still in the socket.
            State::Chunk { .. } => self.refuse(io, i, Refusal::Busy, (true, false)),
            State::Free
            | State::Accepting
            | State::Head { .. }
            | State::Sight(_)
            | State::Answer { .. }
            | State::Body
            | State::Inbound { .. }
            | State::Relay
            | State::Doc { .. }
            | State::Closing => self.close(io, i),
        }
    }

    /// Whether connection `i` has run past its bound at `now_ns`. A bound
    /// not yet running starts now; one that is not running is reset.
    fn past_bound(&mut self, i: usize, now_ns: u64) -> bool {
        let s = self.cfg.sizes;
        let c = &mut self.conns[i];
        let (base, w) = (i * s.window as usize, s.window as usize);
        let next = self.parts[base + c.read.sent as usize % w].at;
        let (bound, running) = match c.state {
            State::Head { .. } => (s.head_ns, true),
            // The first piece looking for a chunk, or for a read of disk,
            // before the head is out; a call waiting for a chunk.
            State::Wait => (s.answer_ns, !c.read.pass && next == At::Due),
            State::Chunk { .. } => (s.answer_ns, true),
            // A send in flight, or a piece whose turn it is waiting for
            // room: past the bound, a body that cannot go on is closed.
            State::Answer { .. } | State::Body => {
                let stuck = c.state == State::Body && matches!(next, At::Due | At::Ready(_));
                (
                    s.answer_ns,
                    stuck || c.flying & (bit(K_SEND) | PART_BITS) != 0,
                )
            }
            // A body must keep coming: each receive restarts the bound.
            State::Inbound { .. } => (s.head_ns, true),
            State::Doc { .. } => (s.answer_ns, c.flying & bit(K_SEND) != 0),
            // Each step of a relay restarts its bound.
            State::Hop => (s.answer_ns, true),
            State::Free | State::Accepting | State::Sight(_) | State::Relay | State::Closing => {
                (0, false)
            }
        };
        if !running {
            c.since = 0;
            return false;
        }
        if c.since == 0 {
            c.since = now_ns.max(1);
            return false;
        }
        now_ns.saturating_sub(c.since) >= bound
    }

    /// Keep the cache's timer in flight while anything is timed.
    pub(crate) fn keep_timer<IO: Io>(&mut self, io: &mut IO) {
        if self.timer || self.told != Told::No || !self.timed() {
            return;
        }
        let op = Op::Timeout {
            nanos: self.cfg.sizes.tick_ns,
        };
        let token = self.token(self.conns.len(), K_TIMER);
        // With no room at the backend, the next poll tries again.
        self.timer = io.submit(token, op).is_ok();
    }

    /// Whether anything is timed: a connection open, a fetch in flight,
    /// an operation of an origin's store, an accept waiting to be tried, a
    /// key table to reread.
    fn timed(&self) -> bool {
        let open = |c: &crate::conn::Conn| !matches!(c.state, State::Free | State::Accepting);
        // A key table rereads its file while the cache listens.
        let rereads = self.verifies() && self.listeners[0].st == crate::listen::Listening::Open;
        self.conns.iter().any(open)
            || rereads
            || self.listeners.iter().any(|l| l.failed)
            || !self.fills.at_rest()
            || self.uploads.any()
            || self.origins_busy()
    }
}
