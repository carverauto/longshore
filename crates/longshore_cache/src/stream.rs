// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A body of more than a block, relayed as it arrives.
//!
//! A PUT, a part or any call sent on whole whose body is longer than a
//! block is sent on to the origin at once, its length declared, and its
//! body follows a piece at a time (`S3::forward` with a body that arrives
//! in pieces): each block of it received from the client into a chunk is
//! fed to the origin's store, and its chunk let go of once the store sent
//! it. At most `serve.stream_chunks` pieces are held a call, the one
//! being received among them: a client faster than the origin waits for a piece to be
//! sent, and none waits on memory the size of its body. Nothing of such a
//! body is kept; what the call may change is forgotten once it is
//! answered, a part's upload kept no more.
//!
//! The origin is asked with `Expect: 100-continue`, and a client that
//! asked the cache so is told `100 Continue` only once the origin said
//! it: a call the origin refuses on its head is refused to the client
//! before it sent any of its body. A client that sends its body without
//! waiting, and is refused before all of it came, is answered as the
//! origin answered once the rest of it was read and let go of, its
//! connection kept.

use crate::cache::Cache;
use crate::conn::State;
use crate::refusal::Refusal;
use crate::relay::RELAYED;
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_s3::s3::SubmitError;

/// A body relayed as it arrives: the write's `chunk` is the one being
/// received into, its `len` the length of that piece.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(crate) struct Streamed {
    /// The body's length, as its head declared it.
    pub(crate) total: u64,
    /// Bytes of the body in the pieces before the one being received.
    pub(crate) before: u64,
    /// Pieces fed to the origin's store, and those it sent: the chunks of
    /// those between are in the cache's `rings`.
    pub(crate) fed: u32,
    pub(crate) taken: u32,
    /// The piece received is whole, and waits to be fed.
    pub(crate) filled: bool,
    /// The client waits for `100 Continue` before it sends the body, and
    /// is told it once the origin said it.
    pub(crate) waiting: bool,
    /// The origin answered before the body was whole: the client is
    /// answered as it answered once the rest of the body was read.
    pub(crate) early: bool,
}

impl Streamed {
    /// A body of `total` bytes, none of it received.
    pub(crate) const fn new(total: u64, expect: bool) -> Streamed {
        Streamed {
            total,
            before: 0,
            fed: 0,
            taken: 0,
            filled: false,
            waiting: expect,
            early: false,
        }
    }

    /// The length of the piece starting `before` bytes in, at most a
    /// block of `block` bytes.
    pub(crate) fn piece_len(&self, block: u32) -> u32 {
        (self.total - self.before).min(u64::from(block)) as u32
    }
}

impl Cache {
    /// Where in the cache's `rings` the chunk of piece `piece` of the body
    /// of `i` is.
    pub(crate) fn ring_at(&self, i: usize, piece: u32) -> usize {
        let n = self.cfg.sizes.stream_chunks as usize;
        i * n + piece as usize % n
    }

    /// The chunks of the pieces of the body of `i` at the origin.
    pub(crate) fn ring_of(&self, i: usize) -> impl Iterator<Item = Extent> + '_ {
        let n = self.cfg.sizes.stream_chunks as usize;
        self.rings[i * n..(i + 1) * n].iter().flatten().copied()
    }

    /// Let go of the chunks of the pieces of the body of `i` at the
    /// origin: the origin's store sends from them no more.
    pub(crate) fn let_go_ring(&mut self, i: usize) {
        let n = self.cfg.sizes.stream_chunks as usize;
        for at in i * n..(i + 1) * n {
            if let Some(chunk) = self.rings[at].take() {
                let _: bool = self.store.release(&mut self.x, chunk);
            }
        }
    }

    /// The piece of the body of `i` being received is whole: feed it to the
    /// origin's store, and receive the next if there is room for it.
    pub(crate) fn piece_filled<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let w = self.conns[i].write;
        let (Some(mut s), Some(chunk)) = (w.stream, w.chunk) else {
            return self.close(io, i);
        };
        let at = usize::from(w.origin);
        let token = RELAYED + i as u64;
        let fed = match self.origins.get_mut(at) {
            Some(s3) => s3.feed(io, token, chunk.buf(), w.len),
            None => Err(SubmitError::Unsupported),
        };
        match fed {
            Ok(()) => {
                let slot = self.ring_at(i, s.fed);
                self.rings[slot] = Some(chunk);
                (s.fed, s.before, s.filled) = (s.fed + 1, s.before + u64::from(w.len), false);
                let write = &mut self.conns[i].write;
                (write.stream, write.chunk) = (Some(s), None);
                self.next_piece(io, i);
            }
            // Not yet: fed again at the next poll.
            Err(SubmitError::Busy) => {
                s.filled = true;
                self.conns[i].write.stream = Some(s);
                self.conns[i].state = State::Relay;
            }
            // The call is no longer the origin's store's to take: what it
            // answered, or that it did not, is told when it ends.
            Err(_) => self.close(io, i),
        }
    }

    /// Receive the next piece of the body of `i`, if any is left and there
    /// is a chunk and room for it; else wait at the origin.
    fn next_piece<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let w = self.conns[i].write;
        let Some(s) = w.stream else {
            return;
        };
        let room = s.fed - s.taken < self.cfg.sizes.stream_chunks;
        let chunk = (s.before < s.total && room)
            .then(|| self.store.take(&mut self.x))
            .flatten();
        let Some(chunk) = chunk else {
            // The body whole, or none to receive it into now: the call
            // waits at the origin.
            self.counts.stream_waits += u64::from(s.before < s.total);
            self.conns[i].state = State::Relay;
            return;
        };
        let block = self.cfg.store.block();
        let write = &mut self.conns[i].write;
        (write.chunk, write.len) = (Some(chunk), s.piece_len(block));
        self.receive(io, i, 0);
    }

    /// Each body relayed as it arrives: let go of the chunks of the pieces
    /// the origin's store sent, feed a piece that waits, and receive on
    /// where there is room again.
    pub(crate) fn poll_streams<IO: Io>(&mut self, io: &mut IO) {
        for i in 0..self.conns.len() {
            let w = self.conns[i].write;
            let Some(mut s) = w.stream.filter(|_| w.relaying) else {
                continue;
            };
            let at = usize::from(w.origin);
            let taken = self
                .origins
                .get(at)
                .and_then(|s3| s3.taken(RELAYED + i as u64));
            let taken = taken.unwrap_or(s.taken).min(s.fed);
            while s.taken < taken {
                let slot = self.ring_at(i, s.taken);
                if let Some(chunk) = self.rings[slot].take() {
                    let _: bool = self.store.release(&mut self.x, chunk);
                }
                s.taken += 1;
            }
            self.conns[i].write.stream = Some(s);
            if self.conns[i].state != State::Relay {
                continue;
            }
            if s.waiting {
                if self
                    .origins
                    .get(at)
                    .is_some_and(|s3| s3.continued(RELAYED + i as u64))
                {
                    self.say_continue(io, i);
                }
            } else if s.filled {
                self.piece_filled(io, i);
            } else if w.chunk.is_none() && s.before < s.total {
                self.next_piece(io, i);
            }
        }
    }

    /// The origin said `100 Continue` to the call of `i`, whose client
    /// waits for it: tell the client, and receive its body.
    fn say_continue<IO: Io>(&mut self, io: &mut IO, i: usize) {
        if let Some(s) = self.conns[i].write.stream.as_mut() {
            s.waiting = false;
        }
        self.tell_continue(io, i);
    }

    /// The origin's store ended the call of `i`, whose body was relayed as
    /// it arrived: let go of the chunks it sent from. Whether the client
    /// is to be answered now as any call is; if not, it is answered here
    /// or once the rest of its body was read.
    pub(crate) fn stream_ended<IO: Io>(&mut self, io: &mut IO, i: usize) -> bool {
        let Some(mut s) = self.conns[i].write.stream else {
            return true;
        };
        self.let_go_ring(i);
        s.taken = s.fed;
        if s.before == s.total && !s.filled {
            self.conns[i].write.stream = Some(s);
            return true;
        }
        self.counts.streams_cut += 1;
        s.early = true;
        // A piece received whole and not sent is read, and let go of.
        if s.filled {
            s.before += u64::from(self.conns[i].write.len);
            s.filled = false;
        }
        self.conns[i].write.stream = Some(s);
        if s.waiting {
            // Told no `100 Continue`, the client sent nothing; it may send
            // its body yet, which ends the connection after the answer.
            self.finish_early(io, i, true);
        } else if !matches!(self.conns[i].state, State::Inbound { .. }) {
            self.drain(io, i);
        }
        false
    }

    /// Read the rest of the body of `i`, which the origin answered before
    /// it was whole, into its chunk and let it go; answer once it is all
    /// read. With no chunk for it, the connection ends with the answer.
    fn drain<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let w = self.conns[i].write;
        let Some(s) = w.stream else {
            return;
        };
        if s.before >= s.total {
            return self.finish_early(io, i, false);
        }
        let chunk = w.chunk.or_else(|| self.store.take(&mut self.x));
        let Some(chunk) = chunk else {
            return self.finish_early(io, i, true);
        };
        let len = s.piece_len(self.cfg.store.block());
        let write = &mut self.conns[i].write;
        (write.chunk, write.len) = (Some(chunk), len);
        self.receive(io, i, 0);
    }

    /// `have` bytes of the rest of a body the origin answered before it
    /// was whole came into the chunk of `i`: let them go, and read on.
    pub(crate) fn drained<IO: Io>(&mut self, io: &mut IO, i: usize, have: u32) {
        let w = self.conns[i].write;
        if have < w.len {
            return self.receive(io, i, have);
        }
        if let Some(s) = self.conns[i].write.stream.as_mut() {
            s.before += u64::from(w.len);
        }
        self.drain(io, i);
    }

    /// Answer the call of `i`, which the origin answered before its body
    /// was whole, now that nothing is received into its chunk; and close
    /// its connection after if `close`.
    fn finish_early<IO: Io>(&mut self, io: &mut IO, i: usize, close: bool) {
        if let Some(chunk) = self.conns[i].write.chunk.take() {
            let _: bool = self.store.release(&mut self.x, chunk);
        }
        self.conns[i].close_after |= close;
        // With no answer of the origin's whole, one the client may try
        // again.
        if !self.answer_origin(io, i) {
            let bodiless = self.conns[i].read.bodiless;
            self.refuse(io, i, Refusal::Unavailable, (true, bodiless));
        }
    }
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tests;
