// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Stopping an operation before it ends by itself: a read a client sent
//! to a cache, past the deadline it gives the cache, before it sends the
//! same read to the origin in the same buffer.

use super::*;

impl S3 {
    /// Whether a request of the operation under `token` has been handed to
    /// the kernel for sending: one that has not cannot have reached the
    /// store, and may be sent elsewhere once cancelled. False if there is
    /// no such operation in progress.
    #[must_use]
    pub fn is_sent(&self, token: u64) -> bool {
        self.slots[..self.cfg.requests_max as usize]
            .iter()
            .enumerate()
            .find(|(_, s)| s.token == token && !matches!(s.state, State::Free | State::Finished))
            .is_some_and(|(i, s)| s.sent || self.client.sent(i as u64))
    }

    /// Stop the operation under `token`: it ends as
    /// `Fatal::Transport(Error::Timeout)`, and is not tried again. At once
    /// if nothing of it is in the kernel; otherwise once the kernel has let
    /// go of its buffers, through [`S3::on_completion`], and then nothing
    /// more lands in its buffer. Whether there was such an operation, not
    /// yet ended. Not for `put`, `head` and `get`, whose own deadline ends
    /// them ([`crate::client::Budget`]).
    pub fn cancel<IO: Io>(&mut self, io: &mut IO, token: u64) -> bool {
        let found = self.slots[..self.cfg.requests_max as usize]
            .iter()
            .position(|s| {
                s.token == token
                    && s.exact.is_none()
                    && matches!(s.state, State::InFlight | State::Waiting { .. })
            });
        let Some(i) = found else {
            return false;
        };
        let cut = Outcome::Fatal(Fatal::Transport(Error::Timeout));
        if matches!(self.slots[i].state, State::Waiting { .. }) {
            self.finish(i, &cut);
            return true;
        }
        self.slots[i].cancelled = true;
        if let Handled::Done(_) = self.client.cancel(io, i as u64) {
            self.finish(i, &cut);
        }
        true
    }
}
