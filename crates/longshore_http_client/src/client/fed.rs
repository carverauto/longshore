// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A request body that arrives in pieces ([`Request::with_body_stream`]):
//! its length sent with the head, each piece sent in turn as the caller
//! feeds it ([`Client::feed`]), and the count of pieces sent told back
//! ([`Client::taken`]), each piece's buffer the caller's again once it is.
//!
//! The head goes with `Expect: 100-continue`, and nothing of the body
//! before the store says `100 Continue`: a store that refuses the request
//! on its head says so at once, before any of the body is sent, and that
//! is the request's answer, its connection not used again.
//!
//! A piece is sent from its buffer as a whole body is, and is taken once
//! its last send completed: by then the backend no longer reads the
//! buffer. While no piece is fed, the request waits, sending nothing; its
//! timeout runs from the last piece fed, and a wait past it ends the
//! request with [`Error::Timeout`].

use super::*;

/// The most pieces fed to a request and not yet sent.
pub const FEED_MOST: usize = 4;

/// The pieces of a body that arrives in pieces.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct Fed {
    /// Bytes of the body not yet sent, those of the piece being sent among
    /// them.
    left: u64,
    /// The pieces fed and not yet being sent, in order from `first`.
    queue: [Option<(BufId, u32)>; FEED_MOST],
    first: u8,
    queued: u8,
    /// Pieces whose every byte was sent.
    taken: u32,
    /// The store has not yet said `100 Continue`: nothing of the body is
    /// sent before it does.
    pub(super) waiting: bool,
    /// Bytes of the store's answer that came behind its `100 Continue`.
    pub(super) heard: u32,
}

impl Fed {
    /// A body of `len` bytes, none of them fed.
    pub(super) const fn new(len: u64) -> Fed {
        Fed {
            left: len,
            queue: [None; FEED_MOST],
            first: 0,
            queued: 0,
            taken: 0,
            waiting: true,
            heard: 0,
        }
    }

    /// The next piece fed, taken off the queue.
    fn pop(&mut self) -> Option<(BufId, u32)> {
        if self.queued == 0 {
            return None;
        }
        let piece = self.queue[usize::from(self.first)].take();
        self.first = ((usize::from(self.first) + 1) % FEED_MOST) as u8;
        self.queued -= 1;
        piece
    }
}

impl Client {
    /// Give the next piece of the body of the request started with
    /// `token`: `len` bytes of `buf`, sent once those before it are. The
    /// buffer is the caller's again once [`Client::taken`] counts it.
    ///
    /// Refused, and nothing changed: [`Error::BadRequest`] if no request
    /// in progress has that token and a body that arrives in pieces, or
    /// the piece is empty or runs past the body's length;
    /// [`Error::Busy`] if [`FEED_MOST`] pieces wait already;
    /// [`Error::Timeout`] if the request ran past its timeout.
    pub fn feed<IO: Io>(
        &mut self,
        io: &mut IO,
        token: u64,
        buf: BufId,
        len: u32,
    ) -> Result<(), Error> {
        let i = self.request_conn(token).ok_or(Error::BadRequest)?;
        let now = io.now_ns();
        let c = &mut self.conns[i];
        if c.timed_out {
            return Err(Error::Timeout);
        }
        let current = c.body.map_or(0, |b| u64::from(b.1));
        let f = c.fed.as_mut().ok_or(Error::BadRequest)?;
        let queued: u64 = f.queue.iter().flatten().map(|p| u64::from(p.1)).sum();
        if len == 0 || current + queued + u64::from(len) > f.left {
            return Err(Error::BadRequest);
        }
        if usize::from(f.queued) == FEED_MOST {
            return Err(Error::Busy);
        }
        let at = (usize::from(f.first) + usize::from(f.queued)) % FEED_MOST;
        f.queue[at] = Some((buf, len));
        f.queued += 1;
        // A piece is progress: the timeout runs from it.
        c.started_at = now;
        if c.state == State::SendWait {
            let _: Handled = self.next_piece(io, i);
        }
        Ok(())
    }

    /// How many pieces of the body of the request started with `token`
    /// were sent whole, their buffers the caller's again; `None` once the
    /// request ended, when every piece fed is the caller's again.
    #[must_use]
    pub fn taken(&self, token: u64) -> Option<u32> {
        let i = self.request_conn(token)?;
        self.conns[i].fed.map(|f| f.taken)
    }

    /// Whether the store said `100 Continue` to the request started with
    /// `token`, whose body arrives in pieces: from then on its pieces are
    /// sent. `None` if no such request is in progress.
    #[must_use]
    pub fn continued(&self, token: u64) -> Option<bool> {
        let i = self.request_conn(token)?;
        self.conns[i].fed.map(|f| !f.waiting)
    }

    /// Send the next piece fed of the body of the request on `i`, wait for
    /// one if none is fed, or, the body sent, receive the response.
    pub(super) fn next_piece<IO: Io>(&mut self, io: &mut IO, i: usize) -> Handled {
        let c = &mut self.conns[i];
        let Some(f) = c.fed.as_mut() else {
            return self.recv_head(io, i, 0);
        };
        if f.waiting {
            return self.recv_head(io, i, 0);
        }
        if f.left == 0 {
            let heard = f.heard;
            return self.recv_head(io, i, heard);
        }
        match f.pop() {
            Some(piece) => {
                c.body = Some(piece);
                self.send_body(io, i, 0);
            }
            None => c.state = State::SendWait,
        }
        Handled::Pending
    }

    /// The piece of the body of the request on `i` being sent is sent
    /// whole: count it, and go on.
    pub(super) fn piece_sent<IO: Io>(&mut self, io: &mut IO, i: usize) -> Handled {
        let c = &mut self.conns[i];
        let len = c.body.take().map_or(0, |b| u64::from(b.1));
        if let Some(f) = c.fed.as_mut() {
            f.left -= len.min(f.left);
            f.taken += 1;
        }
        self.next_piece(io, i)
    }
}

impl Client {
    /// The store answered the request on `i`, which waits to send its body
    /// in pieces, with `100 Continue` and `rest` bytes after it: send the
    /// body. Whether the request waited for it.
    pub(super) fn on_continue<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        rest: u32,
    ) -> Option<Handled> {
        let f = self.conns[i].fed.as_mut().filter(|f| f.waiting)?;
        (f.waiting, f.heard) = (false, rest);
        Some(self.next_piece(io, i))
    }

    /// The store answered the request on `i`, which waits to send its body
    /// in pieces, with its final answer: none of the body was sent, and
    /// the connection is not used again.
    pub(super) fn refused_early(&mut self, i: usize) {
        let c = &mut self.conns[i];
        if c.fed.is_some_and(|f| f.waiting) {
            c.retired = true;
        }
    }
}

#[cfg(test)]
#[path = "fed_tests.rs"]
mod tests;
