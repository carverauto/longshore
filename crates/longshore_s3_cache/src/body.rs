// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An answer's body: its pieces, a block's part each, on their way out
//! through a window of a few places a connection.
//!
//! A piece given a place looks for its block: held in memory where it
//! is ([`Store::find`]), read from disk into a memory chunk
//! ([`Store::read`]), or fetched from the origin into the chunk it will
//! be served from ([`Fills::want`]). The pieces of the window do so at
//! once, and are sent strictly in order, each with a zero-copy send
//! straight from its chunk at its offset and length. The next piece's
//! send follows the first completion of the one before; a piece lets go
//! of its chunk at its send's last completion, and its place then takes
//! the next piece. A send taken short sends the rest when its last
//! completion has come. Over TLS a piece is sealed from its chunk and
//! sent through the connection's stream (`secure`), which completes once,
//! when all of it is on the wire: the pieces then go one after another.
//!
//! [`Store::find`]: crate::store::Store::find
//! [`Store::read`]: crate::store::Store::read
//! [`Fills::want`]: crate::fill::Fills::want

use crate::cache::Cache;
use crate::conn::{bit, At, Part, State, K_PART};
use crate::fill::{FillError, Parts};
use crate::read::refused_fill;
use crate::refusal::Refusal;
use crate::serve::len_of;
use crate::sizes::WINDOW_MOST;
use crate::store::{pieces, Path, StoreError};
use longshore_common::io::{Io, Op};

/// The request numbers a connection gives the fills: a piece's place in
/// the window, or this for the first sight of its path.
pub(crate) const SIGHT: u64 = WINDOW_MOST as u64;
pub(crate) const TAG_EACH: u64 = 32;

impl Cache {
    /// The number the fills know the request of connection `i` by, as it
    /// waits for piece `which`, or for [`SIGHT`].
    pub(crate) const fn tag(&self, i: usize, which: u64) -> u64 {
        i as u64 * TAG_EACH + which
    }

    /// Move the read of `i` on as far as it goes: give its next pieces
    /// their places, send its head once the first piece is in hand, its
    /// next piece once the one before was taken, and end it when its
    /// last piece is done.
    pub(crate) fn pump<IO: Io>(&mut self, io: &mut IO, i: usize) {
        if !matches!(
            self.conns[i].state,
            State::Wait | State::Answer { .. } | State::Body
        ) || !self.place(io, i)
        {
            return;
        }
        let (base, w) = self.window(i);
        let read = self.conns[i].read;
        let next = base + read.sent as usize % w;
        let ready = matches!(self.parts[next].at, At::Ready(_));
        match self.conns[i].state {
            State::Wait if ready => self.head_ready(io, i),
            State::Body if read.sent == read.count => {
                if self.parts[base..base + w].iter().all(|p| p.at == At::Empty) {
                    self.finish(io, i);
                }
            }
            State::Body if ready => self.send_part(io, i, next - base),
            State::Free
            | State::Accepting
            | State::Head { .. }
            | State::Sight(_)
            | State::Wait
            | State::Answer { .. }
            | State::Body
            | State::Chunk { .. }
            | State::Inbound { .. }
            | State::Hop
            | State::Relay
            | State::Doc { .. }
            | State::Closing => {}
        }
    }

    /// Give the read of `i` its next pieces while places are free, each
    /// looking for its block. Whether the read goes on.
    fn place<IO: Io>(&mut self, io: &mut IO, i: usize) -> bool {
        let (base, w) = self.window(i);
        let block = self.cfg.store.block();
        loop {
            let read = self.conns[i].read;
            let j = read.placed as usize % w;
            if read.placed == read.count || self.parts[base + j].at != At::Empty {
                return true;
            }
            let at = if read.placed == 0 {
                read.first
            } else {
                (read.first / u64::from(block) + u64::from(read.placed)) * u64::from(block)
            };
            let Some(piece) = pieces(at, read.last, read.size, block).next() else {
                // A piece past the body: not one the read counts.
                self.fail(io, i, Refusal::Internal);
                return false;
            };
            self.parts[base + j] = Part {
                at: At::Due,
                block: piece.block() as u32,
                off: piece.off(),
                len: piece.bytes(),
                sent: 0,
            };
            self.conns[i].read.placed += 1;
            if !self.look_part(io, (i, j), true) {
                return false;
            }
        }
    }

    /// Piece `j` of the read of `i` is due: hold its block's chunk if it
    /// is in memory, read it from disk if it is there, or fetch it. A
    /// block found in memory is a hit if `first`: if the piece has not
    /// waited for a fetch or a read of it already. Whether the read goes
    /// on.
    pub(crate) fn look_part<IO: Io>(
        &mut self,
        io: &mut IO,
        (i, j): (usize, usize),
        first: bool,
    ) -> bool {
        let (base, _) = self.window(i);
        let read = self.conns[i].read;
        if read.pass {
            return self.pass_part(io, (i, j));
        }
        let block = self.parts[base + j].block;
        if let Some(chunk) = self.store.find(&mut self.x, read.version, block) {
            self.parts[base + j].at = At::Ready(chunk);
            if first {
                self.counts.memory_hits += 1;
            }
            return true;
        }
        match self.store.read(io, &mut self.x, read.version, block) {
            Ok(chunk) => {
                self.parts[base + j].at = At::Reading(chunk);
                return true;
            }
            Err(StoreError::NotOnDisk) => {}
            // No read or no chunk to be had now: again at the next poll.
            Err(_) => return true,
        }
        let tag = self.tag(i, j as u64);
        let from = i * self.cfg.store.sizes.key_max as usize;
        let path = Path::new(read.origin, &self.keys[from..from + read.key_len as usize]);
        let mut on = Parts::new(io, &mut self.x, &mut self.store, &mut self.origins);
        let why = match self.fills.want(&mut on, path, (read.version, block), tag) {
            Ok(waiter) => {
                self.parts[base + j].at = At::Fetching(waiter);
                self.counts.misses += 1;
                return true;
            }
            Err(why) => why,
        };
        // Only the piece whose turn it is, before the head is out, is
        // refused for want of room at the origin: any other is asked for
        // again later, when pieces before it have let go of their chunks.
        // A piece short of a chunk, as when every victim is being written
        // to disk, waits for one, whatever its turn: one frees as such a
        // write ends, and the answer's bound ends the wait if none does.
        let next = read.sent as usize % self.cfg.sizes.window as usize == j;
        let later = !matches!(self.conns[i].state, State::Wait) || !next;
        match why {
            FillError::Stale => self.start_over(io, i),
            FillError::Chunk => return true,
            FillError::Fills | FillError::Waiters | FillError::Refused(_) if later => {
                return true;
            }
            FillError::Fills
            | FillError::Waiters
            | FillError::Refused(_)
            | FillError::Key
            | FillError::Origin
            | FillError::NoSuchBlock
            | FillError::Buffer => self.fail(io, i, refused_fill(why)),
        }
        false
    }

    /// Send piece `j` of the read of `i`, which is in hand, from where
    /// its sends stopped; at the next poll if the backend has no room.
    fn send_part<IO: Io>(&mut self, io: &mut IO, i: usize, j: usize) {
        let (base, _) = self.window(i);
        let p = self.parts[base + j];
        let At::Ready(chunk) = p.at else {
            return;
        };
        let (sock, buf, off, len) = (self.sock(i), chunk.buf(), p.off + p.sent, p.len - p.sent);
        // A connection from another core of the node is a Unix-domain
        // socket, which no kernel sends from in place: an ordinary send,
        // ended by one completion.
        let op = if self.conns[i].clear {
            Op::Send {
                sock,
                buf,
                off,
                len,
                zero_copy: false,
            }
        } else {
            Op::SendZc {
                sock,
                buf,
                off,
                len,
            }
        };
        let kind = K_PART + j as u64;
        if self.put(io, i, kind, op).is_ok() {
            self.parts[base + j].at = At::Sending(chunk);
            self.conns[i].flying |= bit(kind);
            self.conns[i].since = 0;
        }
    }

    /// A completion of the send of piece `j` of connection `i`: the
    /// first of a zero-copy send if `more`, its last if not.
    pub(crate) fn on_part<IO: Io>(
        &mut self,
        io: &mut IO,
        (i, j): (usize, usize),
        result: i32,
        more: bool,
    ) {
        // The deliberate bug the exploration of eviction must find: a
        // send's first completion taken for its last, so that its chunk is
        // let go of while the backend still reads it.
        #[cfg(longshore_mutant = "cache_hold_released_early")]
        let more = more && false;
        let (base, _) = self.window(i);
        let p = self.parts[base + j];
        if !more {
            self.conns[i].flying &= !bit(K_PART + j as u64);
        }
        self.conns[i].since = 0;
        if self.conns[i].state == State::Closing {
            if !more {
                self.let_go(i, j);
            }
            return self.free_if_closed(io, i);
        }
        match p.at {
            At::Sending(chunk) => match len_of(result).min(p.len - p.sent) {
                // Nothing was taken: the connection failed.
                0 => {
                    if more {
                        self.parts[base + j].at = At::Taken(chunk);
                    } else {
                        self.let_go(i, j);
                    }
                    return self.close(io, i);
                }
                n => self.taken(io, (i, j), n, more),
            },
            At::Short(_) if !more => self.send_rest(io, i, j),
            At::Taken(_) if !more => self.let_go(i, j),
            At::Empty
            | At::Due
            | At::Fetching(_)
            | At::Passing
            | At::Reading(_)
            | At::Ready(_)
            | At::Short(_)
            | At::Taken(_) => self.counts.stray += 1,
        }
        self.pump(io, i);
    }

    /// The send of piece `j` of `i` took `n` more of its bytes.
    fn taken<IO: Io>(&mut self, io: &mut IO, (i, j): (usize, usize), n: u32, more: bool) {
        let (base, _) = self.window(i);
        let p = &mut self.parts[base + j];
        let At::Sending(chunk) = p.at else {
            return;
        };
        p.sent += n;
        self.counts.body_bytes += u64::from(n);
        if p.sent < p.len {
            if more {
                p.at = At::Short(chunk);
            } else {
                self.send_rest(io, i, j);
            }
            return;
        }
        self.conns[i].read.sent += 1;
        if more {
            p.at = At::Taken(chunk);
        } else {
            self.let_go(i, j);
        }
    }

    /// Piece `j` of `i` was taken short and its send is over: send the
    /// rest.
    fn send_rest<IO: Io>(&mut self, io: &mut IO, i: usize, j: usize) {
        let (base, _) = self.window(i);
        let p = &mut self.parts[base + j];
        let (At::Short(chunk) | At::Sending(chunk)) = p.at else {
            return;
        };
        // The deliberate bug the exploration must find: the rest of a
        // piece taken short is sent from its start again.
        if cfg!(longshore_mutant = "cache_short_send_starts_over") {
            p.sent = 0;
        }
        p.at = At::Ready(chunk);
        self.send_part(io, i, j);
    }

    /// Piece `j` of `i` is done with its chunk: let go of it, and of the
    /// place.
    fn let_go(&mut self, i: usize, j: usize) {
        let (base, _) = self.window(i);
        if let Some(chunk) = self.parts[base + j].at.chunk() {
            let _: bool = self.store.release(&mut self.x, chunk);
        }
        self.parts[base + j] = Part::EMPTY;
    }

    /// Let go of all the read of `i` waits for, and of every chunk its
    /// pieces hold but those whose sends are in flight, which let go of
    /// theirs at their last completions.
    pub(crate) fn abandon(&mut self, i: usize) {
        if let State::Sight(waiter) = self.conns[i].state {
            let _: bool = self.fills.leave(waiter);
        }
        let (base, w) = self.window(i);
        for j in 0..w {
            match self.parts[base + j].at {
                At::Fetching(waiter) => {
                    let _: bool = self.fills.leave(waiter);
                    self.parts[base + j] = Part::EMPTY;
                }
                // Its block lands in the call's chunk, let go of when
                // the request ends.
                At::Passing => self.parts[base + j] = Part::EMPTY,
                At::Due | At::Reading(_) | At::Ready(_) => self.let_go(i, j),
                At::Empty | At::Sending(_) | At::Short(_) | At::Taken(_) => {}
            }
        }
        let read = &mut self.conns[i].read;
        (read.placed, read.sent) = (read.sent, read.sent);
        // A call relayed lets go of its chunk once nothing uses it.
        if self.write_idle(i) {
            self.end_write(i);
        }
    }
}
