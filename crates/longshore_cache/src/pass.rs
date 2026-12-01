// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A read relayed without caching: of a key under no mode, or of one a
//! write is at the origin for.
//!
//! The object is asked about first with a HEAD, so that the cache weighs
//! the read's conditions and range as for a hit, and so that every GET
//! that follows names the ETag it gave. The body's pieces are fetched one
//! at a time, in order, each a block of the object (asked whole when it
//! is the whole object, so that the origin's checksum comes with it),
//! into a chunk taken from the store; each is sent from its chunk, which
//! is let go of at the send's last completion. Nothing is entered in the
//! store and nothing is learned.
//!
//! The answer's head carries every line of the HEAD's answer that
//! describes the object, kept in the connection's room as the HEAD was
//! answered (`said`); an object whose lines did not come whole, or do not
//! fit, is answered 500, never with some of them.
//!
//! A GET names the HEAD's ETag, and its answer is judged as a fill's is
//! (`fill::judge`): bytes of another version are never sent, so no
//! answer is of two versions. An object that changed starts the read
//! over before the head of its answer went out, and closes the
//! connection after.
//!
//! Each request to the origin is a call of the connection's, as a write
//! is: its token the connection's, counted among the origin's calls in
//! progress while it is there, and its chunk held by the call until the
//! origin's store says it ended, even if the connection closed.

use crate::cache::Cache;
use crate::conn::{At, State, Write};
use crate::fill::judge::{self, Asked, Sight, Verdict};
use crate::fill::Failure;
use crate::read::refusal_of;
use crate::refusal::Refusal;
use crate::relay::RELAYED;
use crate::request::Kind;
use crate::store::{block_len, Version, ETAG_MOST, HEADS_UNKNOWN};
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_s3::report::{ETag, Expect, Limit};
use longshore_s3::s3::{Outcome, SubmitError};

impl Cache {
    /// Relay the read of `i` without caching: ask the origin which
    /// object is at its path. Answered 503 `SlowDown` if the origin has
    /// no room for one more call.
    pub(crate) fn pass<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let r = self.conns[i].read;
        let close = (self.conns[i].close_after, r.bodiless);
        self.conns[i].read.pass = true;
        let kind = if r.bodiless {
            Kind::HeadObject
        } else {
            Kind::GetObject
        };
        self.conns[i].write = Write {
            kind,
            origin: r.origin,
            key_len: r.key_len,
            wrote: self.wrote,
            ..Write::NONE
        };
        match self.pass_send(io, i, None) {
            Ok(()) => (self.conns[i].state, self.conns[i].since) = (State::Relay, 0),
            Err(why) => {
                self.conns[i].write = Write::NONE;
                self.refuse(io, i, refused(why), close);
            }
        }
    }

    /// Piece `j` of the read of `i`, relayed without caching, is due:
    /// fetch its block if no other request of the read is at the origin
    /// and no piece before it waits. Whether the read goes on.
    pub(crate) fn pass_part<IO: Io>(&mut self, io: &mut IO, (i, j): (usize, usize)) -> bool {
        if self.conns[i].write.relaying || self.first_due(i) != Some(j) {
            return true;
        }
        let (base, _) = self.window(i);
        let (r, block) = (self.conns[i].read, self.cfg.store.block());
        let n = self.parts[base + j].block;
        let asked = Asked {
            first: u64::from(n) * u64::from(block),
            len: block_len(r.size, block, u64::from(n)),
            size: r.size,
            whole: r.size <= u64::from(block),
        };
        // No chunk free now: again at the next poll.
        let Some(chunk) = self.store.take(&mut self.x) else {
            return true;
        };
        match self.pass_send(io, i, Some((asked, chunk))) {
            Ok(()) => {
                self.parts[base + j].at = At::Passing;
                self.conns[i].write.chunk = Some(chunk);
                true
            }
            Err(why) => {
                let _: bool = self.store.release(&mut self.x, chunk);
                if why == SubmitError::Busy {
                    return true;
                }
                self.fail(io, i, refused(why));
                false
            }
        }
    }

    /// The place of the first piece of the read of `i`, in the order of
    /// its body, that is due.
    fn first_due(&self, i: usize) -> Option<usize> {
        let (base, w) = self.window(i);
        let r = self.conns[i].read;
        (r.sent..r.placed)
            .map(|n| n as usize % w)
            .find(|j| self.parts[base + j].at == At::Due)
    }

    /// Send the next request of the read of `i` to its origin: a HEAD,
    /// or the GET of `piece`'s block into its chunk, naming the ETag the
    /// HEAD gave. Refused, and nothing sent, if the origin has no room
    /// for one more call or its store takes none.
    fn pass_send<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        piece: Option<(Asked, Extent)>,
    ) -> Result<(), SubmitError> {
        let w = self.conns[i].write;
        let at = usize::from(w.origin);
        if self.writing.get(at).is_none_or(|n| *n >= self.cfg.relays()) {
            return Err(SubmitError::Busy);
        }
        let token = RELAYED + i as u64;
        let fills = self.cfg.fills;
        let deadline = (fills.within_ns != 0).then(|| io.now_ns().saturating_add(fills.within_ns));
        let limit = Limit::new(fills.attempts, deadline);
        let from = i * self.cfg.store.sizes.key_max as usize;
        let key = &self.keys[from..from + w.key_len as usize];
        let key = core::str::from_utf8(key).map_err(|_| SubmitError::BadKey)?;
        let s3 = self.origins.get_mut(at).ok_or(SubmitError::Unsupported)?;
        match piece {
            None => s3.head(io, token, key, &Expect::default(), limit)?,
            Some((asked, chunk)) => {
                let etag = &self.etags[i * ETAG_MOST..];
                let etag = ETag::new(&etag[..usize::from(self.conns[i].read.etag_len)]);
                let expect = Expect::default().with_etag(Some(etag.ok_or(SubmitError::BadKey)?));
                let last = asked.first + u64::from(asked.len) - 1;
                let range = (!asked.whole).then_some((asked.first, last));
                s3.get(io, token, key, range, &expect, chunk.buf(), limit)?;
            }
        }
        self.writing[at] += 1;
        let c = &mut self.conns[i];
        (c.write.counted, c.write.relaying) = (true, true);
        Ok(())
    }

    /// The origin ended the request of the read of `i`, relayed without
    /// caching, with `outcome`. Its call is no longer counted at the
    /// origin.
    pub(crate) fn passed<IO: Io>(&mut self, io: &mut IO, i: usize, outcome: &Outcome) {
        match self.conns[i].state {
            State::Closing => {
                self.end_write(i);
                self.free_if_closed(io, i);
            }
            State::Relay => {
                // Answered or not, the read waits for nothing now.
                self.conns[i].state = State::Wait;
                self.pass_head(io, i, outcome);
            }
            State::Free
            | State::Accepting
            | State::Head { .. }
            | State::Sight(_)
            | State::Wait
            | State::Answer { .. }
            | State::Body
            | State::Chunk { .. }
            | State::Inbound { .. }
            | State::Doc { .. } => self.pass_got(io, i, outcome),
        }
    }

    /// The HEAD of the read of `i` ended with `outcome`: weigh the read
    /// against the object it describes, or fail it as the origin said.
    fn pass_head<IO: Io>(&mut self, io: &mut IO, i: usize, outcome: &Outcome) {
        let Some(answer) = judge::answered(outcome) else {
            return self.fail(io, i, Refusal::Unavailable);
        };
        let facts = judge::facts(&answer, None);
        // The lines that describe it go with the answer whole, or the
        // read is not answered as if they were all there were.
        let described = self.conns[i].read.heads_len != HEADS_UNKNOWN;
        let failure = match (judge::sight(&facts), answer.etag()) {
            (Sight::Object(_), Some(_)) if !described => Failure::Body,
            (Sight::Object(size), Some(etag)) if etag.as_bytes().len() <= ETAG_MOST => {
                let (bytes, mut held) = (etag.as_bytes(), [0u8; ETAG_MOST]);
                held[..bytes.len()].copy_from_slice(bytes);
                self.etags[i * ETAG_MOST..i * ETAG_MOST + bytes.len()].copy_from_slice(bytes);
                self.conns[i].read.etag_len = bytes.len() as u8;
                // No version of the store's: none is looked for.
                return self.serve_known(io, i, (Version(0), size), &held[..bytes.len()]);
            }
            (Sight::Gone, _) => Failure::Origin(404),
            (Sight::Refused(status), _) => Failure::Origin(status),
            (Sight::Object(_) | Sight::Wrong, _) => Failure::Body,
        };
        self.fail(io, i, refusal_of(failure));
    }

    /// The GET of a block of the read of `i` ended with `outcome`: its
    /// piece is in hand, or the read starts over or fails.
    fn pass_got<IO: Io>(&mut self, io: &mut IO, i: usize, outcome: &Outcome) {
        let Some(chunk) = self.conns[i].write.chunk.take() else {
            self.counts.stray += 1;
            return;
        };
        let (base, w) = self.window(i);
        let passing = (0..w).find(|j| self.parts[base + j].at == At::Passing);
        let Some(j) = passing.filter(|_| self.conns[i].read.pass) else {
            // The read let go of the piece: nobody waits for the block.
            let _: bool = self.store.release(&mut self.x, chunk);
            return;
        };
        let r = self.conns[i].read;
        let (n, block) = (self.parts[base + j].block, self.cfg.store.block());
        let asked = Asked {
            first: u64::from(n) * u64::from(block),
            len: block_len(r.size, block, u64::from(n)),
            size: r.size,
            whole: r.size <= u64::from(block),
        };
        let etag = &self.etags[i * ETAG_MOST..i * ETAG_MOST + usize::from(r.etag_len)];
        let verdict = judge::answered(outcome)
            .map(|answer| judge::block(&judge::facts(&answer, Some(etag)), &asked));
        if verdict == Some(Verdict::Block) {
            self.parts[base + j].at = At::Ready(chunk);
            self.counts.passed_blocks += 1;
            if let Some(next) = self.first_due(i) {
                if !self.pass_part(io, (i, next)) {
                    return;
                }
            }
            return self.pump(io, i);
        }
        let _: bool = self.store.release(&mut self.x, chunk);
        self.parts[base + j].at = At::Due;
        match verdict {
            Some(Verdict::Changed) => self.start_over(io, i),
            Some(Verdict::Gone) => self.fail(io, i, Refusal::NoSuchKey),
            Some(Verdict::Refused(status)) => self.fail(io, i, refusal_of(Failure::Origin(status))),
            Some(Verdict::Wrong) => self.fail(io, i, Refusal::Internal),
            Some(Verdict::Block) | None => self.fail(io, i, Refusal::Unavailable),
        }
    }

    /// The ETag of the read of `i` relayed without caching.
    pub(crate) fn pass_etag(&self, i: usize) -> &[u8] {
        let len = usize::from(self.conns[i].read.etag_len);
        &self.etags[i * ETAG_MOST..i * ETAG_MOST + len]
    }
}

/// What a request the origin's store did not take is answered with.
const fn refused(why: SubmitError) -> Refusal {
    match why {
        SubmitError::Busy => Refusal::Busy,
        SubmitError::BadKey | SubmitError::BadRange | SubmitError::BadPart => Refusal::Internal,
        SubmitError::Unsupported => Refusal::NotImplemented,
    }
}
