// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The check at rest: whether a cache's own books agree with each other,
//! and with its store's and its fills'.
//!
//! Called by the tests after every step, between two calls of the cache.
//! It reads nothing but the cache, changes nothing and allocates nothing.

use crate::cache::{Cache, Told};
use crate::conn::{bit, Answer, At, Conn, State, Want, K_PART, K_RECV, K_SEND, PART_BITS};
use crate::hop::Hop;
use crate::listen::Listening;
use crate::request::Kind;
use crate::uploads::Up;
use longshore_common::io::extents::Extent;

/// What [`Cache::audit`] found: which books disagree.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Broken {
    what: &'static str,
}

impl Broken {
    pub(crate) const fn new(what: &'static str) -> Broken {
        Broken { what }
    }

    /// Which books disagree.
    #[must_use]
    pub const fn what(&self) -> &'static str {
        self.what
    }
}

pub(crate) const ACCEPT: &str = "the accept in flight and the slot kept for it disagree";
pub(crate) const IDLE_SLOT: &str = "a slot with no connection has something in flight or waiting";
pub(crate) const HEAD_FULL: &str = "a head as long as its buffer is still being read";
pub(crate) const HEAD_OPS: &str = "a head being read has not exactly its receive";
pub(crate) const ANSWER_DONE: &str = "an answer sent whole is still being sent";
pub(crate) const ANSWER_OPS: &str = "an answer being sent has not exactly its send";
pub(crate) const HOP: &str = "a relay to an owner and its connection disagree";
pub(crate) const WAIT_OPS: &str = "a read that waits has something in flight on its socket";
pub(crate) const CLOSING_OPS: &str = "a closing slot waits for nothing";
pub(crate) const LISTENER: &str = "the listener's close and its state disagree";
pub(crate) const STOPPED: &str = "reported stopped with something left";
pub(crate) const PARTS_IDLE: &str = "a connection that sends no body has pieces of one";
pub(crate) const PART_OPS: &str = "a piece's send and the sends in flight disagree";
pub(crate) const PART_HOLD: &str = "a piece names a chunk that is not held";
pub(crate) const PART_ORDER: &str = "the pieces of a body are not where their order puts them";
pub(crate) const WAITERS: &str = "the requests the fills keep are not those that wait";
pub(crate) const BODY_OPS: &str = "a body being received has not exactly its receive";
pub(crate) const CALL: &str = "a call relayed and its connection's state disagree";
pub(crate) const RELAYS: &str = "the calls counted at an origin are not those in progress";
pub(crate) const CALL_HOLD: &str = "a call's chunk, or an upload's part, is not held";
pub(crate) const UPLOAD: &str = "an upload's entry and its parts disagree";
pub(crate) const CHANGING: &str =
    "the writes counted as changing their objects are not those at the origin";
pub(crate) const PASS: &str = "a piece fetched without caching has not its request at the origin";

impl Cache {
    /// Whether the cache's books agree: every slot has exactly the
    /// operations its state calls for, every piece of a body is where
    /// the order of the body puts it and holds a chunk that is held,
    /// every request the fills keep waits here, the accept in flight has
    /// its slot, a cache that reported itself stopped holds nothing, each
    /// connection's TLS is where its state puts it; and
    /// the books of the fills and the store, given the chunks the
    /// pieces hold, agree too.
    pub fn audit(&self) -> Result<(), Broken> {
        if let Some(what) = self.broken() {
            return Err(Broken { what });
        }
        self.fills.audit(&self.x)?;
        if let Some(keys) = self.keys() {
            keys.audit()?;
        }
        let mut held = self.scratch.borrow_mut();
        held.clear();
        let room = held.capacity();
        let parts = self.parts.iter().filter_map(|p| p.at.chunk());
        let rings = self.rings.iter().flatten().copied();
        let calls = self
            .conns
            .iter()
            .flat_map(|c| c.write.chunks())
            .chain(rings)
            .chain(self.hops.iter().flatten().filter_map(|h| h.chunk));
        let held_all = parts
            .chain(self.fills.held())
            .chain(calls)
            .chain(self.uploads.held());
        held.extend(held_all.take(room));
        self.store.audit(&self.x, &held)
    }

    fn broken(&self) -> Option<&'static str> {
        let kept = |c: &&Conn| c.state == State::Accepting;
        let accepting = self.listeners.iter().filter(|l| l.accepting).count();
        if self.conns.iter().filter(kept).count() != accepting {
            return Some(ACCEPT);
        }
        for (i, c) in self.conns.iter().enumerate() {
            let hop = self.hops[i];
            if let Some(what) = slot(c, hop, self.cfg.head_max).or_else(|| self.parts_broken(i)) {
                return Some(what);
            }
        }
        if let Some(what) = self.calls_broken() {
            return Some(what);
        }
        #[cfg(feature = "tls-core")]
        if let Some(what) = self.tls_broken() {
            return Some(what);
        }
        if self
            .listeners
            .iter()
            .any(|l| l.want_close && l.st != Listening::Closing)
        {
            return Some(LISTENER);
        }
        let sights = self
            .conns
            .iter()
            .filter(|c| matches!(c.state, State::Sight(_)));
        let fetching = self
            .parts
            .iter()
            .filter(|p| matches!(p.at, At::Fetching(_)));
        if (sights.count() + fetching.count()) as u32 != self.fills.waiting() {
            return Some(WAITERS);
        }
        let held = self.conns.iter().any(|c| c.state != State::Free);
        let busy = held || !self.fills.at_rest() || self.timer || self.uploads.any();
        if self.told != Told::No && (busy || !self.listeners_shut()) {
            return Some(STOPPED);
        }
        None
    }

    /// What is wrong with the pieces of connection `i`, if anything.
    fn parts_broken(&self, i: usize) -> Option<&'static str> {
        let c = &self.conns[i];
        let (base, w) = self.window(i);
        let parts = &self.parts[base..base + w];
        for (j, p) in parts.iter().enumerate() {
            let flying = c.flying & bit(K_PART + j as u64) != 0;
            if flying != p.at.flying() {
                return Some(PART_OPS);
            }
            if p.at.chunk().is_some_and(|chunk| !self.held_enough(chunk)) {
                return Some(PART_HOLD);
            }
        }
        let reading = match c.state {
            State::Wait | State::Body => true,
            State::Answer { .. } => matches!(c.answer, Answer::Read(_)),
            // What was in flight when it closed lets go at its end.
            State::Closing => {
                let gone = |p: &crate::conn::Part| p.at == At::Empty || p.at.flying();
                return (!parts.iter().all(gone)).then_some(PARTS_IDLE);
            }
            State::Free
            | State::Accepting
            | State::Head { .. }
            | State::Sight(_)
            | State::Chunk { .. }
            | State::Inbound { .. }
            | State::Hop
            | State::Relay
            | State::Doc { .. } => false,
        };
        if !reading {
            return (!parts.iter().all(|p| p.at == At::Empty)).then_some(PARTS_IDLE);
        }
        let r = c.read;
        if r.sent > r.placed || r.placed > r.count || r.placed - r.sent > w as u32 {
            return Some(PART_ORDER);
        }
        let ordered = parts.iter().enumerate().all(|(j, p)| {
            let j = j as u32;
            let w = w as u32;
            // The last piece the place took, and whether it is taken.
            let n = (r.placed > j).then(|| {
                let top = r.placed - 1;
                top - (top - j) % w
            });
            let done = n.is_none_or(|n| n < r.sent);
            match p.at {
                At::Empty | At::Taken(_) => done,
                At::Sending(_) | At::Short(_) => {
                    !done && n == Some(r.sent) && c.state == State::Body
                }
                At::Due | At::Fetching(_) | At::Passing | At::Reading(_) | At::Ready(_) => !done,
            }
        });
        (!ordered).then_some(PART_ORDER)
    }

    /// What is wrong with the calls relayed and the uploads kept, if
    /// anything: a call at the origin is one whose connection waits for
    /// it or closes; each origin counts exactly the calls in progress at
    /// it; every chunk a call or an upload holds is held; an upload
    /// that is not open keeps no part.
    fn calls_broken(&self) -> Option<&'static str> {
        let changing = |c: &&Conn| c.write.relaying && c.write.changes();
        if self.conns.iter().filter(changing).count() != self.changing as usize {
            return Some(CHANGING);
        }
        for (i, c) in self.conns.iter().enumerate() {
            let w = c.write;
            // A read relayed without caching fetches its pieces while it
            // waits for one or sends the others.
            let passing =
                c.read.pass && matches!(c.state, State::Wait | State::Answer { .. } | State::Body);
            // A body relayed as it arrives is received while its call is
            // at the origin.
            let streaming = w.stream.is_some()
                && matches!(c.state, State::Inbound { .. } | State::Answer { .. });
            let at_origin =
                passing || streaming || matches!(c.state, State::Relay | State::Closing);
            let (base, window) = self.window(i);
            let parts = &self.parts[base..base + window];
            let fetched = parts.iter().filter(|p| p.at == At::Passing).count();
            if fetched > usize::from(passing && w.relaying && w.chunk.is_some()) {
                return Some(PASS);
            }
            let idle = w.kind == Kind::Other;
            if (w.relaying && (!at_origin || !w.counted))
                || (idle && (w.counted || w.chunk.is_some() || w.into.is_some()))
            {
                return Some(CALL);
            }
            if w.chunks()
                .chain(self.ring_of(i))
                .any(|chunk| !self.held_enough(chunk))
            {
                return Some(CALL_HOLD);
            }
        }
        for (n, count) in self.writing.iter().enumerate() {
            let counted = |c: &&Conn| c.write.counted && usize::from(c.write.origin) == n;
            if self.conns.iter().filter(counted).count() != *count as usize {
                return Some(RELAYS);
            }
        }
        for (u, entry) in self.uploads.table.iter().enumerate() {
            let parts = self.uploads.parts_of(u);
            let keeps = parts.iter().any(|k| k.chunk.is_some());
            if entry.up != Up::Open && keeps {
                return Some(UPLOAD);
            }
            if parts
                .iter()
                .filter_map(|k| k.chunk)
                .any(|c| !self.held_enough(c))
            {
                return Some(CALL_HOLD);
            }
        }
        None
    }

    /// Whether `chunk` is held at least once for each piece, each
    /// request of the fills, each call and each upload's part that holds
    /// it.
    fn held_enough(&self, chunk: Extent) -> bool {
        let same = |other: &Extent| other.buf() == chunk.buf();
        let parts = self.parts.iter().filter_map(|p| p.at.chunk());
        let rings = self.rings.iter().flatten().copied();
        let calls = self
            .conns
            .iter()
            .flat_map(|c| c.write.chunks())
            .chain(self.hops.iter().flatten().filter_map(|h| h.chunk))
            .chain(rings);
        let holders = parts.filter(same).count()
            + self.fills.held().filter(same).count()
            + calls.filter(same).count()
            + self.uploads.held().filter(same).count();
        self.x
            .holds(chunk)
            .is_some_and(|holds| usize::from(holds) >= holders)
    }
}

/// What is wrong with slot `c`, if anything.
fn slot(c: &Conn, hop: Option<Hop>, head_max: u32) -> Option<&'static str> {
    // A relay in progress is its connection's state; one that failed or
    // is over winds down beside whatever the connection does next, its
    // socket's operations its own.
    let peers = c.flying & crate::hop::PEER_BITS != 0;
    match hop {
        Some(h) if !h.over() && c.state != State::Hop => return Some(HOP),
        None if peers || c.state == State::Hop => return Some(HOP),
        Some(_) | None => {}
    }
    let c = &Conn {
        flying: c.flying & !crate::hop::PEER_BITS,
        ..*c
    };
    // Exactly `kind` in flight, or waiting to be submitted, and nothing else.
    let only = |kind: u64, want: Want| {
        let submitted = c.flying == bit(kind) && c.want == Want::Nothing;
        let waiting = c.flying == 0 && c.want == want;
        submitted || waiting
    };
    match c.state {
        // A relay's operations are the relay's to keep in order (`hop`).
        State::Hop => None,
        State::Free | State::Accepting => {
            (c.flying != 0 || c.want != Want::Nothing || c.ahead != 0).then_some(IDLE_SLOT)
        }
        State::Head { have } if have >= head_max => Some(HEAD_FULL),
        State::Head { .. } => (!only(K_RECV, Want::Recv)).then_some(HEAD_OPS),
        State::Sight(_) | State::Wait => {
            (c.flying != 0 || c.want != Want::Nothing).then_some(WAIT_OPS)
        }
        State::Answer { off, len } if off >= len => Some(ANSWER_DONE),
        State::Answer { .. } => (!only(K_SEND, Want::Send)).then_some(ANSWER_OPS),
        State::Body => {
            (c.flying & !PART_BITS != 0 || c.want != Want::Nothing).then_some(ANSWER_OPS)
        }
        // Nothing of the call is taken before it has its chunk.
        State::Chunk { .. } if c.write.counted || c.write.chunk.is_some() => Some(CALL),
        State::Chunk { .. } => (c.flying != 0 || c.want != Want::Nothing).then_some(WAIT_OPS),
        State::Inbound { have } if have >= c.write.len || c.write.chunk.is_none() => Some(CALL),
        State::Inbound { .. } => (!only(K_RECV, Want::Recv)).then_some(BODY_OPS),
        State::Relay if !c.write.relaying => Some(CALL),
        State::Relay => (c.flying != 0 || c.want != Want::Nothing).then_some(WAIT_OPS),
        State::Doc { off, len } if off >= len => Some(ANSWER_DONE),
        State::Doc { .. } if c.write.chunk.is_none() => Some(CALL),
        State::Doc { .. } => (!only(K_SEND, Want::Send)).then_some(ANSWER_OPS),
        // Its close in flight or waiting, what else it had still in
        // flight, or its call at the origin, which it is freed after.
        State::Closing => {
            let waits = c.flying != 0 || c.want == Want::Close || c.write.relaying || hop.is_some();
            (!waits).then_some(CLOSING_OPS)
        }
    }
}

#[cfg(test)]
#[path = "audit_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "audit_parts_tests.rs"]
mod parts_tests;

#[cfg(test)]
#[path = "audit_pass_tests.rs"]
mod pass_tests;
