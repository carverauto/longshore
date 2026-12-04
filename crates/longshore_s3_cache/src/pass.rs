// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A read relayed without caching: of a key under no mode, of one a write
//! is at the origin for, of a version, a part or with overrides of its
//! answer, with a customer's key, or of an object the origin refused to
//! the cache's own fetch.
//!
//! The origin answers it, not the cache. A HEAD is sent on whole and its
//! answer passed on as it came. A GET is first asked of the origin as a
//! HEAD with every header and parameter of the client's, its range and
//! its conditions among them, so that the origin weighs them: unless
//! that says the body is an object's bytes, more than a block, with an
//! ETag, the GET itself is sent on whole and its answer, refusal and
//! document and all, passed on as it came.
//!
//! A body of more than a block goes in pieces. The answer's head is the
//! HEAD's: its status and every line of its, as the origin gave them.
//! Its bytes are fetched one block at a time, in order, each by a GET
//! with the client's headers and parameters but for its range, its
//! conditions and a part's number, naming the block's bytes of the object
//! and the ETag the HEAD gave (`carry::block_of`), into a chunk taken
//! from the store; each is sent from its chunk, which is let go of at
//! the send's last completion. Nothing is entered in the store and
//! nothing is learned.
//!
//! A `GetPart` has no HEAD at S3, and takes no condition: it is first
//! asked for its first byte alone, with every other header of the
//! client's, and that answer stands for the HEAD's, but for its range.
//! Its blocks are fetched by range alone, keeping the part's number, and
//! a block whose ETag is not the one the first answer gave is another
//! part's. A part fetched in blocks comes without its checksum, which S3
//! gives only with the whole part.
//!
//! A GET's answer is judged as a fill's is (`fill::judge`): bytes of
//! another version are never sent, so no answer is of two versions. An
//! object that changed starts the read over before the head of its
//! answer went out, and closes the connection after.
//!
//! Each request to the origin is a call of the connection's, as a write
//! is: its token the connection's, counted among the origin's calls in
//! progress while it is there, and its chunk held by the call until the
//! origin's store says it ended, even if the connection closed.

use crate::answer::ReadStatus;
use crate::cache::Cache;
use crate::carry;
use crate::conn::{At, State, Write};
use crate::fill::judge::{self, Asked, Verdict};
use crate::range::{Range, Resolved};
use crate::refusal::Refusal;
use crate::relay::RELAYED;
use crate::request::{self, Kind, Request, Target};
use crate::store::{block_len, Version, ETAG_MOST, HEADS_UNKNOWN};
use crate::write;
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_http_client::head::parse_request;
use longshore_s3::report::Limit;
use longshore_s3::s3::{Forward, Method, Outcome, SubmitError};
use longshore_s3::sigv4::verify::QUERY_TEXT_MAX;

mod query;
mod span;
use query::{client_query, range_of, RANGE_MOST};

/// The range a `GetPart` is first asked for, in place of a HEAD.
const PROBE: &str = "bytes=0-0";

impl Cache {
    /// Relay the read of `i` without caching: a HEAD whole; a GET first
    /// asked of the origin as a HEAD. Answered 503 `SlowDown` if the
    /// origin has no room for one more call.
    pub(crate) fn pass<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let r = self.conns[i].read;
        if r.bodiless {
            return self.forward_read(io, i);
        }
        let close = (self.conns[i].close_after, r.bodiless);
        self.conns[i].read.pass = true;
        self.conns[i].write = Write {
            kind: Kind::GetObject,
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

    /// Send the read of `i` on to its origin whole, and answer it as the
    /// origin does: before its head went out. After, its connection is
    /// closed, as a status cannot be taken back.
    pub(crate) fn forward_read<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let c = self.conns[i];
        if !matches!(c.state, State::Head { .. } | State::Sight(_) | State::Wait) {
            return self.close(io, i);
        }
        self.abandon(i);
        self.end_write(i);
        let r = c.read;
        let read = &mut self.conns[i].read;
        (read.pass, read.count, read.placed, read.sent) = (false, 0, 0, 0);
        read.forwarded = true;
        let bytes: &[u8] = &io.buf(self.rx(i))[..c.head_len as usize];
        let Ok(Some(head)) = parse_request(bytes, self.cfg.head_max as usize) else {
            return self.refuse(io, i, Refusal::Internal, (c.close_after, r.bodiless));
        };
        let ask = write::ask(&head, bytes, c.head_len + c.ahead);
        let request = Request {
            method: request::Method::of(head.method(bytes)),
            kind: Kind::Forward,
            target: Target {
                origin: r.origin,
                key_len: r.key_len as usize,
            },
            upload: None,
            uncached: true,
            customer_key: false,
            get_part: false,
        };
        self.admit(io, i, &request, ask);
    }

    /// Piece `j` of the read of `i`, relayed without caching, is due:
    /// fetch its block if no other request of the read is at the origin
    /// and no piece before it waits. Whether the read goes on.
    pub(crate) fn pass_part<IO: Io>(&mut self, io: &mut IO, (i, j): (usize, usize)) -> bool {
        if self.conns[i].write.relaying || self.first_due(i) != Some(j) {
            return true;
        }
        let (base, _) = self.window(i);
        let asked = self.asked(i, self.parts[base + j].block);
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

    /// What the fetch of block `n` of the read of `i` asks for.
    fn asked(&self, i: usize, n: u32) -> Asked {
        let (r, block) = (self.conns[i].read, self.cfg.store.block());
        Asked {
            first: u64::from(n) * u64::from(block),
            len: block_len(r.size, block, u64::from(n)),
            size: r.size,
            whole: false,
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

    /// Send the next request of the read of `i` to its origin: the HEAD
    /// of the client's request, or the GET of `piece`'s block into its
    /// chunk, naming the ETag the HEAD gave. Refused, and nothing sent,
    /// if the origin has no room for one more call or its store takes
    /// none.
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
        let fills = self.cfg.fills;
        let deadline = (fills.within_ns != 0).then(|| io.now_ns().saturating_add(fills.within_ns));
        let limit = Limit::new(fills.attempts, deadline);
        let mut query = [0u8; QUERY_TEXT_MAX];
        let get_part = self.conns[i].read.get_part;
        let (query_len, options) = {
            let head_len = self.conns[i].head_len as usize;
            let bytes: &[u8] = &io.buf(self.rx(i))[..head_len];
            // A part's number names a `GetPart`'s part, not a block.
            let block = piece.is_some() && !get_part;
            let query_len = client_query(bytes, self.cfg.head_max, block, &mut query)?;
            let options = match piece {
                None if get_part => carry::probe_of(bytes, PROBE),
                None => carry::forwarded_of(bytes),
                Some((asked, _)) => {
                    let mut range = [0u8; RANGE_MOST];
                    let range = range_of(asked, &mut range);
                    let etag = &self.etags[i * ETAG_MOST..];
                    let etag = &etag[..usize::from(self.conns[i].read.etag_len)];
                    let etag = core::str::from_utf8(etag).map_err(|_| SubmitError::BadKey)?;
                    carry::block_of(bytes, range, (!get_part).then_some(etag))
                }
            };
            (query_len, options.map_err(|_| SubmitError::BadKey)?)
        };
        let from = i * self.cfg.store.sizes.key_max as usize;
        let key = &self.keys[from..from + w.key_len as usize];
        let key = core::str::from_utf8(key).map_err(|_| SubmitError::BadKey)?;
        let call = match piece {
            // Its one byte is kept beside the answer's head.
            None if get_part => Forward::new(Method::Get, key),
            None => Forward::new(Method::Head, key),
            Some((_, chunk)) => Forward::new(Method::Get, key).into_buf(chunk.buf()),
        };
        let call = call.with_query(&query[..query_len]);
        let token = RELAYED + i as u64;
        let s3 = self.origins.get_mut(at).ok_or(SubmitError::Unsupported)?;
        s3.forward(io, token, &call, &options, limit)?;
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
            | State::Hop
            | State::Doc { .. } => self.pass_got(io, i, outcome),
        }
    }

    /// The HEAD of the read of `i` ended with `outcome`: its body goes in
    /// blocks if it is an object's bytes of more than one, with an ETag;
    /// else the GET is sent on whole.
    fn pass_head<IO: Io>(&mut self, io: &mut IO, i: usize, outcome: &Outcome) {
        let Some(answer) = judge::answered(outcome) else {
            return self.fail(io, i, Refusal::Unavailable);
        };
        let r = self.conns[i].read;
        let block = u64::from(self.cfg.store.block());
        let described = r.heads_len != HEADS_UNKNOWN;
        let etag = answer.etag().filter(|e| e.as_bytes().len() <= ETAG_MOST);
        let span = span::described(&answer, r, block);
        if r.get_part && span.is_some() {
            self.conns[i].read.said_status = 200;
        }
        let (Some((status, first, last, size)), Some(etag), true) = (span, etag, described) else {
            return self.forward_read(io, i);
        };
        // An origin that answered a ranged HEAD with the whole object, as
        // S3 does not: the range is weighed as S3 weighs it.
        let (status, first, last) = match (status, self.client_range(io, i, size)) {
            (
                ReadStatus::Ok,
                Some(Resolved::Part {
                    first: from,
                    last: to,
                }),
            ) => {
                self.conns[i].read.said_status = 206;
                (ReadStatus::Partial, from, to)
            }
            (ReadStatus::Ok, Some(Resolved::Unsatisfiable)) => return self.forward_read(io, i),
            _ => (status, first, last),
        };
        // No more than a block: the origin answers the GET itself.
        if last - first < block {
            return self.forward_read(io, i);
        }
        let bytes = etag.as_bytes();
        self.etags[i * ETAG_MOST..i * ETAG_MOST + bytes.len()].copy_from_slice(bytes);
        let count = (last / block - first / block + 1) as u32;
        let read = &mut self.conns[i].read;
        read.etag_len = bytes.len() as u8;
        // No version of the store's: none is looked for.
        (read.version, read.size, read.status) = (Version(0), size, status);
        (read.first, read.last, read.checksums) = (first, last, false);
        (read.count, read.placed, read.sent) = (count, 0, 0);
        self.pump(io, i);
    }

    /// The range the client's read of `i` asks for, of an object of
    /// `size` bytes; `None` if it names none, or its head does not read.
    fn client_range<IO: Io>(&mut self, io: &mut IO, i: usize, size: u64) -> Option<Resolved> {
        let bytes: &[u8] = &io.buf(self.rx(i))[..self.conns[i].head_len as usize];
        let head = parse_request(bytes, self.cfg.head_max as usize).ok()??;
        let fields = head.fields();
        let _: &[u8] = fields.header(bytes, "range")?;
        Some(Range::of(fields, bytes).resolve(size))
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
        let asked = self.asked(i, self.parts[base + j].block);
        let etag = self.pass_etag(i);
        let get_part = self.conns[i].read.get_part;
        let verdict = judge::answered(outcome).map(|answer| {
            let facts = judge::facts(&answer, Some(etag));
            // Asked for by range alone, a `GetPart`'s block is one only
            // if its ETag says whose bytes these are.
            let unnamed = get_part && facts.same != Some(true);
            match judge::block(&facts, &asked) {
                Verdict::Block if unnamed => Verdict::Wrong,
                verdict @ (Verdict::Block
                | Verdict::Changed
                | Verdict::Gone
                | Verdict::Refused(_)
                | Verdict::Wrong) => verdict,
            }
        });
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
            // The origin's own answer, if the head has not gone out.
            Some(Verdict::Gone | Verdict::Refused(_)) => self.forward_read(io, i),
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
        SubmitError::BadKey
        | SubmitError::BadRange
        | SubmitError::BadPart
        | SubmitError::TooLarge => Refusal::Internal,
        SubmitError::Unsupported => Refusal::NotImplemented,
    }
}

#[cfg(test)]
#[path = "pass_tests.rs"]
mod tests;
