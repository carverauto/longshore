// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Armed accept/receive and ring free list wired to `ultrastate_sim::Sockets`.

use super::*;
use ultrastate_sim::{NetError, RecvState};

impl Virtual {
    pub(super) fn give_back_ring(&mut self, id: BufId) {
        let idx = (id.get() - self.ring_base) as usize;
        assert!(!self.ring_in_free[idx], "ring buffer already in ring");
        self.ring_in_free[idx] = true;
        self.ring_free[self.ring_free_len] = idx as u16;
        self.ring_free_len += 1;
    }

    pub(super) fn attempt_accept_armed(&mut self, listener: Sock) -> Option<Attempt> {
        match self
            .sockets
            .accept_into_range(listener.get(), self.accept_start, self.accept_len)
        {
            Ok(Some(slot_idx)) => {
                self.armed_accepted[slot_idx as usize] = true;
                Some(Attempt::new(count_result(slot_idx), true, None))
            }
            Ok(None) => None,
            Err(NetError::NoFileSlots) => Some(Attempt::single(-ENFILE)),
            Err(e) => Some(Attempt::single(net::net_errno(e))),
        }
    }

    pub(super) fn attempt_recv_armed(
        &mut self,
        sock: Sock,
        pool: &mut [u8],
        limits: &Limits,
    ) -> Option<Attempt> {
        match self.sockets.recv_state(sock.get()) {
            RecvState::Reset => return Some(Attempt::single(-ECONNRESET)),
            RecvState::NotOpen => return Some(Attempt::single(-EPIPE)),
            RecvState::ReadShut | RecvState::Eof => return Some(Attempt::single(0)),
            RecvState::Empty => return None,
            RecvState::Data(_) => {}
        }
        if self.sockets.maybe_reset(sock.get(), &mut self.rng) {
            return Some(Attempt::single(-ECONNRESET));
        }
        if self.ring_free_len == 0 {
            return Some(Attempt::single(-ENOBUFS));
        }
        self.ring_free_len -= 1;
        let ring_idx = self.ring_free[self.ring_free_len];
        self.ring_in_free[ring_idx as usize] = false;
        let buf_id = BufId::new(self.ring_base + u32::from(ring_idx));
        let cap = limits.ring_buffer_size();
        let dst = limits.range(buf_id, 0, cap);
        let n = self
            .sockets
            .take_rx(sock.get(), &mut pool[dst], &mut self.rng, true);
        Some(Attempt::new(count_result(n), true, Some(buf_id)))
    }

    pub(super) fn connect_unix(&mut self, sock: Sock, path_with_nul: &[u8]) -> Option<i32> {
        self.sim_connect_unix(sock, path_with_nul)
    }
}
