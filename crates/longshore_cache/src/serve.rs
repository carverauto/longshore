// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A connection's life: its request heads read, each answered once, and
//! its end.
//!
//! The cache holds nothing yet, so every request that can be read is
//! answered 503 `SlowDown`: the answer of a cache that cannot serve, which
//! S3 clients retry. What cannot be read as a request is answered 400.

use crate::cache::Cache;
use crate::conn::{bit, Conn, State, Want, K_CLOSE, K_RECV, K_SEND};
use crate::refusal::{self, Refusal};
use longshore_common::io::Io;
use longshore_http_client::head::parse_request;

impl Cache {
    /// A completion of operation `kind` of connection `i`.
    pub(crate) fn on_conn<IO: Io>(&mut self, io: &mut IO, i: usize, kind: u64, result: i32) {
        if kind > K_CLOSE || self.conns[i].flying & bit(kind) == 0 {
            self.counts.stray += 1;
            return;
        }
        self.conns[i].flying &= !bit(kind);
        match (self.conns[i].state, kind) {
            (State::Closing, _) => self.free_if_closed(io, i),
            (State::Head { have }, K_RECV) => self.on_received(io, i, have, result),
            (State::Answer { off, len }, K_SEND) => self.on_sent(io, i, (off, len), result),
            (State::Free | State::Accepting | State::Head { .. } | State::Answer { .. }, _) => {
                self.counts.stray += 1;
            }
        }
    }

    /// A receive into the head of `i`, which had `have` bytes, completed.
    fn on_received<IO: Io>(&mut self, io: &mut IO, i: usize, have: u32, result: i32) {
        match len_of(result) {
            // The peer finished, or the connection failed.
            0 => self.close(io, i),
            n => self.read_head(io, i, have + n),
        }
    }

    /// The receive buffer of `i` holds `have` bytes: answer the request at
    /// its start if its head is whole, read on if it is not.
    pub(crate) fn read_head<IO: Io>(&mut self, io: &mut IO, i: usize, have: u32) {
        let rx = self.rx(i);
        let bytes = &io.buf(rx)[..have as usize];
        let head = match parse_request(bytes, self.cfg.head_max as usize) {
            Ok(Some(head)) => head,
            Ok(None) => {
                self.conns[i].state = State::Head { have };
                return self.submit(io, i, K_RECV);
            }
            Err(_) => return self.answer(io, i, Refusal::Bad, true, false),
        };
        let fields = head.fields();
        let head_len = fields.head_len() as u32;
        // A body is not read: the connection ends with the answer.
        let body = fields.chunked() || fields.content_length().is_some_and(|n| n > 0);
        let close = body || fields.close();
        let bodiless = head.method(bytes) == b"HEAD";
        // What follows a head with no body is the next request.
        let ahead = if close { 0 } else { have - head_len };
        io.buf(rx)
            .copy_within(head_len as usize..(head_len + ahead) as usize, 0);
        self.conns[i].ahead = ahead;
        self.counts.requests += 1;
        self.answer(io, i, Refusal::Busy, close, bodiless);
    }

    /// Answer the request of `i` with `what`, and close after it if
    /// `close`.
    fn answer<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        what: Refusal,
        close: bool,
        bodiless: bool,
    ) {
        let len = refusal::write(io.buf(self.tx(i)), what, close, bodiless);
        let c = &mut self.conns[i];
        (c.answer, c.close_after) = (what, close);
        c.state = State::Answer { off: 0, len };
        self.submit(io, i, K_SEND);
    }

    /// A send of the answer of `i`, which had `off` of its `len` bytes
    /// sent, completed.
    fn on_sent<IO: Io>(&mut self, io: &mut IO, i: usize, (off, len): (u32, u32), result: i32) {
        let off = match len_of(result) {
            // Nothing was taken: the connection failed.
            0 => return self.close(io, i),
            n => off + n,
        };
        if off < len {
            // The deliberate bug the exploration must find: the rest of an
            // answer taken short is sent from its start again.
            let from = if cfg!(longshore_mutant = "cache_short_send_starts_over") {
                0
            } else {
                off
            };
            self.conns[i].state = State::Answer { off: from, len };
            return self.submit(io, i, K_SEND);
        }
        match self.conns[i].answer {
            Refusal::Busy => self.counts.busy += 1,
            Refusal::Bad => self.counts.bad += 1,
        }
        if self.conns[i].close_after {
            return self.close(io, i);
        }
        // What of the next request is here already is read as a head:
        // answered if it is whole, read on if it is not, or not begun.
        let have = core::mem::take(&mut self.conns[i].ahead);
        self.read_head(io, i, have);
    }

    /// Close connection `i`: whatever it has in flight ends with the
    /// close, and the slot is free once all of it has completed.
    pub(crate) fn close<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let c = &mut self.conns[i];
        (c.state, c.want) = (State::Closing, Want::Nothing);
        self.submit(io, i, K_CLOSE);
    }

    /// Free the closing slot `i` once nothing of it is in flight or
    /// waits to be submitted.
    fn free_if_closed<IO: Io>(&mut self, io: &mut IO, i: usize) {
        if self.conns[i].flying != 0 || self.conns[i].want != Want::Nothing {
            return;
        }
        self.conns[i] = Conn::FREE;
        self.counts.closed += 1;
        self.accept(io);
    }
}

/// The bytes a completion's result says were moved; none for an error.
fn len_of(result: i32) -> u32 {
    u32::try_from(result).unwrap_or(0)
}
