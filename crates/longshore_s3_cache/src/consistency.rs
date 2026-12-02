// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The modes at serving, and where a write and the reads of its key meet.
//!
//! A key is served under the mode of the longest prefix of it in the
//! cache's table ([`Cache::with_modes`]); one under no rule is relayed
//! without caching (`pass`). A cache given no table keeps every key of
//! every origin under `immutable`, as it did before it had modes.
//!
//! A hit asks nothing under `immutable`; nothing under `through` but
//! once for a path kept from an earlier run; nothing under `ttl` while
//! the path was confirmed within the period on the cache's clock; and
//! always under `validate`. Asking is one HEAD a version of a path,
//! shared by the requests whose mode takes its answer (`Fills::confirm`):
//! under `validate` those that came before it was sent, so a read never
//! takes the answer of a question asked before it came; under `ttl` those
//! that came within the period of its sending, as a confirmation counts
//! from when its question was sent. Confirmed, the blocks are served;
//! another object, the read starts over against it; any other answer, or
//! none, fails the read. A first sight is shared by the same rule.
//!
//! A write relayed through the cache and the reads of its key meet here,
//! in every mode:
//!
//! - a read that comes while a write of its key is at the origin is
//!   relayed without caching, and keeps nothing;
//! - before the write is answered the path is forgotten, or learned at
//!   the version just written (`relayed`, `keep`);
//! - at that moment every first sight of the path in flight is spoiled,
//!   since it may bring the object as it was before ([`Fills::spoil`]);
//!   a block's fetch names its version, which the path has left, and
//!   enters nothing; a question about a version learns nothing but a
//!   confirmation of the version written, and forgets the path if it
//!   says another object;
//! - two writes of one key at the origin together keep nothing of
//!   either, as which landed last is not known;
//! - a listing in flight when a write was answered teaches nothing.
//!
//! So, with every writer writing through the cache, a read that starts
//! after a write was answered never returns the object as it was before
//! it. A client that wrote around the cache says so with a notice,
//! `POST /<bucket>/<key>?x-longshore-notice` signed with a write grant
//! of the key: the cache forgets the path, as at a write's answer, and
//! answers `204 No Content`. Until the notice comes, another client may
//! read the object as it was.
//!
//! [`Fills::spoil`]: crate::fill::Fills::spoil

use crate::body::{SIGHT, TAG_EACH};
use crate::cache::Cache;
use crate::conn::{Answer, State, K_SEND};
use crate::fill::Parts;
use crate::forget::Forgets;
use crate::modes::{Mode, Modes};
use crate::read::refused_fill;
use crate::refusal::Refusal;
use crate::reply::{self, Reply};
use crate::request::Request;
use crate::store::{Path, Version};
use longshore_common::io::Io;

/// The number a connection gives the fills for its question whether the
/// path of its read is still at the version it knows.
pub(crate) const CONFIRM: u64 = SIGHT + 1;
const _: () = assert!(CONFIRM < TAG_EACH);

impl Cache {
    /// Keep each key under the mode of the rule of its origin with the
    /// longest prefix of it in `modes`, and relay without caching every
    /// key under no rule. A cache built without this keeps every key of
    /// every origin under `immutable`.
    #[must_use]
    pub fn with_modes(mut self, modes: Modes) -> Cache {
        self.modes = Some(modes);
        self
    }

    /// The table of modes the cache was given, if it was.
    #[must_use]
    pub const fn modes(&self) -> Option<&Modes> {
        self.modes.as_ref()
    }

    /// The mode `path` is served under; `None`: relayed without caching.
    pub(crate) fn mode_of(&self, path: Path<'_>) -> Option<Mode> {
        match &self.modes {
            None => Some(Mode::Immutable),
            Some(modes) => modes.mode(path.origin(), path.key()),
        }
    }

    /// Whether a write that changes `path` is at the origin: nothing
    /// is looked at while no such write is.
    pub(crate) fn writing_path(&self, path: Path<'_>) -> bool {
        if self.changing == 0 {
            return false;
        }
        let key_max = self.cfg.store.sizes.key_max as usize;
        self.conns.iter().enumerate().any(|(j, c)| {
            let (w, from) = (c.write, j * key_max);
            let at = w.relaying && w.changes() && w.origin == path.origin();
            // A DeleteObjects names its keys in its body: any may be one.
            let any = w.forgets == Forgets::Keys;
            at && (any || self.keys[from..from + w.key_len as usize] == *path.key())
        })
    }

    /// A write of the key at `key_len` of connection `i`'s room, of
    /// `origin`, was answered, or a client said it wrote the key: the
    /// first sights of it in flight are spoiled, the other writes of it
    /// at the origin keep nothing, and the listings in flight teach
    /// nothing. Whether another write of it was at the origin.
    pub(crate) fn landed(&mut self, i: usize, (origin, key_len): (u16, u32)) -> bool {
        let key_max = self.cfg.store.sizes.key_max as usize;
        let from = i * key_max;
        let path = Path::new(origin, &self.keys[from..from + key_len as usize]);
        let _: u32 = self.fills.spoil(path);
        self.wrote = self.wrote.wrapping_add(1);
        let mut others = false;
        for j in 0..self.conns.len() {
            let w = self.conns[j].write;
            let at = j != i && w.relaying && w.changes() && w.origin == origin;
            let theirs = &self.keys[j * key_max..j * key_max + w.key_len as usize];
            if at && theirs == path.key() {
                self.conns[j].write.overlapped = true;
                others = true;
            }
        }
        others
    }

    /// Whether what the origin acknowledged of the write of `i` is
    /// kept: its key is under a mode, no other write of it was at the
    /// origin with it, and it is not under a customer's key.
    pub(crate) fn keeps(&self, i: usize) -> bool {
        let w = self.conns[i].write;
        let from = i * self.cfg.store.sizes.key_max as usize;
        let path = Path::new(w.origin, &self.keys[from..from + w.key_len as usize]);
        !w.overlapped && !w.customer_key && self.mode_of(path).is_some()
    }

    /// Ask the origin whether the path of the read of `i` is still at
    /// `version` before it is served, taking the answer of a question
    /// already sent at or after `sent_from`.
    pub(crate) fn confirm<IO: Io>(
        &mut self,
        io: &mut IO,
        i: usize,
        (version, sent_from): (Version, u64),
    ) {
        let c = self.conns[i];
        let close = (c.close_after, c.read.bodiless);
        let from = i * self.cfg.store.sizes.key_max as usize;
        let path = Path::new(
            c.read.origin,
            &self.keys[from..from + c.read.key_len as usize],
        );
        let tag = self.tag(i, CONFIRM);
        let mut on = Parts::new(io, &mut self.x, &mut self.store, &mut self.origins);
        match self
            .fills
            .confirm_from(&mut on, path, version, tag, sent_from)
        {
            Ok(waiter) => self.conns[i].state = State::Sight(waiter),
            Err(why) => self.refuse(io, i, refused_fill(why), close),
        }
    }

    /// The request of `i` is a client's notice that it wrote the object
    /// `request` names at the origin: forget the path as a write's
    /// answer does, and answer `204 No Content`, closing after it if
    /// `close`.
    pub(crate) fn notice<IO: Io>(&mut self, io: &mut IO, i: usize, request: &Request, close: bool) {
        let (origin, key_len) = (request.target.origin, request.target.key_len as u32);
        let _: bool = self.landed(i, (origin, key_len));
        let from = i * self.cfg.store.sizes.key_max as usize;
        let path = Path::new(origin, &self.keys[from..from + key_len as usize]);
        let _: bool = self.store.forget(&mut self.x, path);
        let Some(len) = reply::write(io.buf(self.tx(i)), &Reply::NoContent, close) else {
            return self.refuse(io, i, Refusal::Internal, (close, false));
        };
        let c = &mut self.conns[i];
        (c.answer, c.close_after) = (Answer::Noticed, close);
        (c.state, c.since) = (State::Answer { off: 0, len }, 0);
        self.submit(io, i, K_SEND);
    }
}
