// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A GET or HEAD of an object: the path looked up, and asked of the
//! origin if the cache does not know it; the conditions and the range
//! read against what it knows; and the head of the answer written once
//! the first piece of the body is in hand, so that a fetch that fails
//! before it can still be answered with the origin's word.
//!
//! A request whose object turned out to have changed starts over: it
//! looks the path up again, as the fills' contract asks. It does so a few
//! times at most, and is then answered 503, which S3 clients retry.

use crate::answer::{self, ReadHead, ReadStatus};
use crate::cache::Cache;
use crate::conditions::{self, Verdict};
use crate::conn::{Answer, State, K_SEND};
use crate::fill::{Failure, FillError, Parts};
use crate::modes::{fresh, sent_from, Freshness, Mode};
use crate::range::{Range, Resolved};
use crate::refusal::Refusal;
use crate::store::{Path, Version, ETAG_MOST};
use longshore_common::io::Io;
use longshore_http_client::head::parse_request;

/// Times a read starts over, or looks again after the fills answered,
/// before it is answered 503.
pub(crate) const TRIES_MOST: u8 = 4;

/// What a fill that failed is answered with: the origin's 404 and 403
/// as they are, 503 for what may go better if tried again, 500 for the
/// rest.
pub(crate) const fn refusal_of(failure: Failure) -> Refusal {
    match failure {
        Failure::Origin(404) => Refusal::NoSuchKey,
        Failure::Origin(403) => Refusal::Denied,
        Failure::Origin(429 | 500..=599) | Failure::Transport => Refusal::Unavailable,
        // No room in the cache for it: 503 `SlowDown`.
        Failure::Unkept => Refusal::Busy,
        Failure::Origin(_) | Failure::Body | Failure::Changed => Refusal::Internal,
    }
}

/// What a fetch that was not asked for is answered with: 503 `SlowDown`
/// when the cache has no room for it now, 500 for what cannot happen to
/// a request read whole.
pub(crate) const fn refused_fill(why: FillError) -> Refusal {
    match why {
        FillError::Fills | FillError::Waiters | FillError::Chunk | FillError::Refused(_) => {
            Refusal::Busy
        }
        FillError::Key
        | FillError::Origin
        | FillError::Stale
        | FillError::NoSuchBlock
        | FillError::Buffer => Refusal::Internal,
    }
}

impl Cache {
    /// The path of the read of connection `i`.
    pub(crate) fn path_of(&self, i: usize) -> Path<'_> {
        let read = &self.conns[i].read;
        let from = i * self.cfg.store.sizes.key_max as usize;
        Path::new(read.origin, &self.keys[from..from + read.key_len as usize])
    }

    /// Look up the object of the read of `i`: answer it if the cache
    /// knows it and its mode lets it be served, ask the origin whether
    /// it is current if not, or ask what is there if the cache does not
    /// know it. A key under no mode, or one a write is at the origin
    /// for, is relayed without caching.
    pub(crate) fn look_up<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let close = (self.conns[i].close_after, self.conns[i].read.bodiless);
        self.conns[i].read.pass = false;
        let read = self.conns[i].read;
        let from = i * self.cfg.store.sizes.key_max as usize;
        let path = Path::new(read.origin, &self.keys[from..from + read.key_len as usize]);
        let mode = self
            .mode_of(path)
            .filter(|_| !self.writing_path(path) && !read.uncached);
        let Some(mode) = mode else {
            return self.pass(io, i);
        };
        // The clock is read only for a mode that keeps time.
        let now = match mode {
            Mode::Ttl { .. } => io.now_ns(),
            Mode::Immutable | Mode::Through | Mode::Validate => 0,
        };
        // The oldest question already sent whose answer the read may
        // take as its own.
        let sent = sent_from(mode, now);
        if let Some(known) = self.store.known(path) {
            let fresh = fresh(mode, known.confirmed_ns(), now);
            // Nothing of an object is served without what describes it:
            // the origin is asked about it first, and an object whose
            // lines the cache cannot keep is relayed.
            let described = known.headers().is_some();
            let mut etag = [0u8; ETAG_MOST];
            let len = known.etag().len();
            etag[..len].copy_from_slice(known.etag());
            let object = (known.version(), known.size());
            if (fresh == Freshness::Confirm || !described) && !read.asked {
                return self.confirm(io, i, (object.0, sent));
            }
            if !described {
                self.counts.undescribed += 1;
                return self.pass(io, i);
            }
            return self.serve_known(io, i, object, &etag[..len]);
        }
        let tag = self.tag(i, crate::body::SIGHT);
        let mut on = Parts::new(io, &mut self.x, &mut self.store, &mut self.origins);
        match self.fills.sight_from(&mut on, path, tag, sent) {
            Ok(waiter) => self.conns[i].state = State::Sight(waiter),
            Err(why) => self.refuse(io, i, refused_fill(why), close),
        }
    }

    /// The read of `i` is of `version` of an object of `size` bytes at
    /// `etag`: weigh its conditions and its range, and answer.
    pub(crate) fn serve_known<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        (version, size): (Version, u64),
        etag: &[u8],
    ) {
        let c = self.conns[i];
        let close = (c.close_after, c.read.bodiless);
        let bytes: &[u8] = &io.buf(self.rx(i))[..c.head_len as usize];
        let Ok(Some(head)) = parse_request(bytes, self.cfg.head_max as usize) else {
            return self.refuse(io, i, Refusal::Internal, close);
        };
        let fields = head.fields();
        let mode = fields.header(bytes, "x-amz-checksum-mode");
        let checksums = mode.is_some_and(|m| m.trim_ascii().eq_ignore_ascii_case(b"ENABLED"));
        let known = self.store.known(self.path_of(i));
        let modified = known
            .and_then(|k| k.headers())
            .and_then(conditions::last_modified);
        let (status, first, last) = match conditions::check(fields, bytes, etag, modified) {
            // The origin answers what does not hold, as it does.
            Verdict::Failed | Verdict::NotModified => return self.forward_read(io, i),
            Verdict::Serve => match Range::of(fields, bytes).resolve(size) {
                Resolved::Whole => (ReadStatus::Ok, 0, size.saturating_sub(1)),
                Resolved::Part { first, last } => (ReadStatus::Partial, first, last),
                Resolved::Unsatisfiable => {
                    return self.refuse(io, i, Refusal::Unsatisfiable { size }, close);
                }
            },
        };
        let empty = size == 0 || status == ReadStatus::NotModified;
        let block = self.cfg.store.block();
        let count = if empty || c.read.bodiless {
            0
        } else {
            (last / u64::from(block) - first / u64::from(block) + 1) as u32
        };
        let read = &mut self.conns[i].read;
        (read.version, read.size, read.status) = (version, size, status);
        read.checksums = checksums;
        (read.first, read.last) = (first, last);
        (read.count, read.placed, read.sent) = (count, 0, 0);
        if count == 0 {
            return self.write_head(io, i);
        }
        self.conns[i].state = State::Wait;
        self.pump(io, i);
    }

    /// The first piece of the body of the read of `i` is in hand: send
    /// the head, if the object is still the version the pieces are of.
    pub(crate) fn head_ready<IO: Io>(&mut self, io: &mut IO, i: usize) {
        self.write_head(io, i);
    }

    /// Write the head of the answer to the read of `i`, and send it: of
    /// the object the HEAD of a read relayed without caching described,
    /// every piece having been asked for at its ETag; else of the version
    /// the pieces are of, if the store still knows the path at it and
    /// what describes it, the read starting over if not.
    fn write_head<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let c = self.conns[i];
        let r = c.read;
        let length = match r.status {
            ReadStatus::NotModified => 0,
            ReadStatus::Ok | ReadStatus::Partial if r.size == 0 => 0,
            ReadStatus::Ok | ReadStatus::Partial => r.last - r.first + 1,
        };
        let tx = self.tx(i);
        let head = |etag, heads| ReadHead {
            status: r.status,
            etag,
            length,
            range: (r.status == ReadStatus::Partial).then_some((r.first, r.last, r.size)),
            heads,
            checksums: r.checksums,
            close: c.close_after,
        };
        let written = if r.pass {
            let lines = self.pass_heads(i);
            let range = Some((r.first, r.last, r.size));
            answer::write_origin(
                io.buf(tx),
                r.said_status,
                lines,
                (length, range),
                c.close_after,
            )
        } else {
            let known = self.store.known(self.path_of(i));
            let current = known.filter(|known| known.version() == r.version);
            let Some((etag, heads)) = current.and_then(|k| Some((k.etag(), k.headers()?))) else {
                return self.start_over(io, i);
            };
            answer::write_read(io.buf(tx), &head(etag, heads))
        };
        let Some(len) = written else {
            return self.refuse(io, i, Refusal::Internal, (c.close_after, r.bodiless));
        };
        let slot = &mut self.conns[i];
        slot.answer = Answer::Read(r.status);
        (slot.state, slot.since) = (
            State::Answer {
                off: 0,
                len: len as u32,
            },
            0,
        );
        self.submit(io, i, K_SEND);
    }

    /// The object of the read of `i` changed under it, or was not to be
    /// found where the fills said: before its head went out it starts
    /// over, a few times at most; after, its connection is closed, as a
    /// status cannot be taken back.
    pub(crate) fn start_over<IO: Io>(&mut self, io: &mut IO, i: usize) {
        let c = self.conns[i];
        if !matches!(c.state, State::Sight(_) | State::Wait) {
            return self.close(io, i);
        }
        self.abandon(i);
        if c.read.tries >= TRIES_MOST {
            return self.refuse(io, i, Refusal::Busy, (c.close_after, c.read.bodiless));
        }
        self.conns[i].read.tries += 1;
        self.look_up(io, i);
    }

    /// The read of `i` cannot be answered: with `what` if its head has
    /// not gone out, by closing its connection if it has.
    pub(crate) fn fail<IO: Io>(&mut self, io: &mut IO, i: usize, what: Refusal) {
        let c = self.conns[i];
        if matches!(c.state, State::Sight(_) | State::Wait) {
            self.refuse(io, i, what, (c.close_after, c.read.bodiless));
        } else {
            self.close(io, i);
        }
    }
}
