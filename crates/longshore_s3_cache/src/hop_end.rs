// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The end of a relay to the owner: its failure, answered 503 when it may
//! be, and the wind-down that closes its socket and lets go of its chunk
//! only once nothing of it is in flight.

use super::{Phase, K_HOP_OPEN, PEER_BITS, PEER_KINDS};
use crate::cache::Cache;
use crate::conn::{bit, Answer, State, Want, K_RECV, K_SEND};
use crate::refusal::Refusal;
use longshore_common::io::{Io, Op};

impl Cache {
    /// The relay of `i` failed: answered 503 if nothing of the owner's
    /// answer went to the client and none of its body is being read, its
    /// connection closed if not.
    pub(super) fn hop_failed<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let Some(hop) = self.hops[i] else {
            return self.close(io, i);
        };
        self.counts.hops_failed += 1;
        // A client's operation in flight, or the owner's answer begun.
        let client = matches!(
            hop.phase,
            Phase::Tell { .. }
                | Phase::PullBody { .. }
                | Phase::PassHead { .. }
                | Phase::PullAnswer
                | Phase::PassAnswer { .. }
        );
        let close = self.conns[i].close_after || hop.body_left > 0;
        self.hop_abandon(io, i);
        if client {
            return self.close(io, i);
        }
        self.conns[i].state = State::Wait;
        self.refuse(
            io,
            i,
            Refusal::Unavailable,
            (close, self.conns[i].read.bodiless),
        );
    }

    /// The relay of `i` ran past its bound: as an owner not reached.
    pub(crate) fn hop_timed_out<IO: Io>(&mut self, io: &mut IO, i: usize) {
        self.hop_failed(io, i);
    }

    /// The exchange relayed for `i` is over: as any answer's, the
    /// connection reads its next request or closes.
    pub(super) fn hop_done<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let status = self.hops[i].map_or(0, |h| h.status);
        self.hop_abandon(io, i);
        self.conns[i].answer = Answer::Hopped(status);
        self.finish(io, i);
    }

    /// The relay of `i` is over or failed: what it has in flight ends,
    /// its socket is closed if it may be open, and its chunk is let go
    /// of once nothing is received into it or sent from it.
    pub(crate) fn hop_abandon<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let Some(mut hop) = self.hops[i] else {
            return;
        };
        if !hop.failed {
            let c = &mut self.conns[i];
            hop.failed = true;
            hop.lent = matches!(hop.phase, Phase::PullBody { .. } | Phase::PassAnswer { .. });
            // A connect in flight may yet open the socket.
            hop.open |= hop.phase == Phase::Open && c.flying & bit(K_HOP_OPEN) != 0;
            // An operation of the relay's that waited for room is not sent.
            if matches!(c.want, Want::Hop(_)) {
                c.want = Want::Nothing;
            }
            self.hops[i] = Some(hop);
        }
        self.hop_wind_down(io, i);
    }

    /// A completion of kind `kind` of the relay of `i` that failed or is
    /// over.
    pub(super) fn hop_settle<IO: Io>(&mut self, io: &mut IO, i: usize, kind: u64) {
        if let Some(hop) = self.hops[i].as_mut() {
            if hop.phase == Phase::Shut && kind == u64::from(hop.shut) {
                hop.open = false;
            }
        }
        self.hop_wind_down(io, i);
    }

    /// Wind down the relay of `i` that failed or is over: close its socket
    /// if it may be open, by a kind with nothing in flight, which ends
    /// what is; once nothing is, let go of its chunk and of it.
    pub(crate) fn hop_wind_down<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let Some(mut hop) = self.hops[i].filter(|h| h.failed) else {
            return;
        };
        let flying = self.conns[i].flying;
        if hop.open {
            let closing = hop.phase == Phase::Shut && flying & bit(u64::from(hop.shut)) != 0;
            if closing {
                return;
            }
            let Some(kind) = PEER_KINDS.into_iter().find(|k| flying & bit(*k) == 0) else {
                return;
            };
            (hop.phase, hop.shut) = (Phase::Shut, kind as u8);
            let op = Op::Close {
                sock: self.hop_sock(i),
            };
            hop.wanting = io.submit(self.token(i, kind), op).is_err();
            if !hop.wanting {
                self.conns[i].flying |= bit(kind);
            }
            self.hops[i] = Some(hop);
            return;
        }
        let lent = hop.lent && flying & (bit(K_RECV) | bit(K_SEND)) != 0;
        if flying & PEER_BITS != 0 || lent {
            return;
        }
        if let Some(chunk) = hop.chunk {
            let _: bool = self.store.release(&mut self.x, chunk);
        }
        self.hops[i] = None;
    }

    /// Submit the relay of `i`'s operation `kind`, or leave it wanting if
    /// the backend has no room.
    pub(crate) fn hop_submit<IO: Io>(&mut self, io: &mut IO, i: usize, kind: u64) {
        self.submit(io, i, kind);
    }
}
