// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reading and writing through a cache: a lane's second store, whose
//! operations each go to the shard of the cache that owns their key.
//!
//! A fetch, a stat, a `head`, a `get`, a store, an erase, a copy (by
//! destination) and a plain `put` (without Object Lock headers) of a key go
//! to its owner. A read the owner has not answered by the deadline is
//! cancelled, and once the kernel has let go of its buffer the same read
//! goes to the origin in it; one the owner could not take (no connection,
//! 503) goes there at once. A write goes the same way when it was not sent;
//! a write sent and not answered is the caller's unknown outcome. Uploads in
//! parts, listings, `get_part`, `put` carrying Object Lock headers, and
//! Object Lock operations go directly to the origin.
//!
//! A key mutated at the origin directly (including a failed-over write, a
//! `put` carrying Object Lock headers, `put_object_retention`,
//! `put_object_legal_hold`, or `erase_version`) is kept in a table of the
//! lane's: read from the origin while it is there, and told to its owner
//! (`POST /<bucket>/<key>?x-longshore-notice`) on the lane's schedule
//! until the owner takes it. A table that is full sends every read of the
//! lane to the origin until it has room.

use super::super::lane::{Finished, Kind, Request, KEY_MAX};
use crate::membership::Membership;
use crate::options::Options;
use crate::report::{End, Limit};
use crate::s3::{Fatal, Forward, Method, Outcome, S3};
use crate::shards::Shards;
use longshore_common::io::Io;
use std::net::SocketAddr;
use std::sync::Arc;

/// Keys written at the origin a lane keeps for their notices.
pub const WRITTEN_MOST: usize = 256;
/// Notices in flight at once: the cache store's operations past the
/// callers'.
pub const NOTICES: u32 = 4;

/// Where an operation of the lane went.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Side {
    /// To the origin, as without a cache.
    Origin,
    /// To the owner, at `since` on the lane's clock; `cut` once cancelled
    /// at the deadline.
    Cache { since: u64, cut: bool },
}

/// How a lane reaches a cache.
pub struct Route {
    pub(super) s3: S3,
    membership: Arc<Membership>,
    seen: u64,
    map: Shards,
    bucket: String,
    deadline_ns: u64,
    pub(super) sides: Box<[Side]>,
    /// The request of each operation at the owner, sent again at the
    /// origin when the owner cannot answer it.
    held: Box<[Option<Request>]>,
    /// Keys written at the origin, and whether a notice of each is in
    /// flight, and under which of the notices' operations.
    written: Box<[Option<Written>]>,
    /// A key was written at the origin when the table was full.
    overflow: bool,
}

#[derive(Clone, Copy)]
struct Written {
    key: [u8; KEY_MAX],
    len: u16,
    notice: Option<u32>,
}

impl Route {
    /// A route through the cache whose shards `membership` holds, its
    /// bucket `bucket` as the cache names it, over the store `s3`: the
    /// cache's, signing with the client's cache credentials, path-style,
    /// with at least `operations` + [`NOTICES`] operations and one attempt
    /// each. A read not answered within `deadline_ns` goes to the origin.
    #[must_use]
    pub fn new(s3: S3, membership: Arc<Membership>, bucket: &str, deadline_ns: u64) -> Route {
        Route {
            s3,
            membership,
            seen: 0,
            map: Shards::new(),
            bucket: bucket.to_string(),
            deadline_ns,
            sides: Box::new([]),
            held: Box::new([]),
            written: vec![None; WRITTEN_MOST].into_boxed_slice(),
            overflow: false,
        }
    }

    /// Room for a lane of `operations` operations.
    pub(super) fn sized(mut self, operations: u32) -> Route {
        self.sides = vec![Side::Origin; operations as usize].into_boxed_slice();
        self.held = vec![None; operations as usize].into_boxed_slice();
        self
    }

    /// The store of the cache, for its counters.
    pub fn store(&self) -> &S3 {
        &self.s3
    }

    /// The map the lane routes by.
    #[must_use]
    pub fn shards(&self) -> &Shards {
        &self.map
    }

    /// Keys written at the origin the lane has not yet told their owner.
    #[must_use]
    pub fn untold(&self) -> usize {
        self.written.iter().flatten().count()
    }

    /// Take the map published since the one held, if any was.
    pub(super) fn look(&mut self) {
        if let Some((count, map)) = self.membership.since(self.seen) {
            (self.seen, self.map) = (count, map);
        }
    }

    /// The shard that owns `key`, and the host its connections are kept
    /// apart as: `None` if no shard is known for it.
    fn owner(&self, key: &[u8]) -> Option<(SocketAddr, u16)> {
        let owner = self.map.owner(self.bucket.as_bytes(), key)?;
        let node = self.map.node(owner.node)?;
        let port = *node.ports().get(usize::from(owner.core))?;
        let addr = SocketAddr::new(node.addr()?, port);
        Some((addr, crate::shards::host_id(addr)))
    }

    /// Where request `r` goes: to the owner of its key, if it is one the
    /// cache takes and nothing sends it to the origin.
    pub(super) fn target(&self, r: &Request) -> Option<(SocketAddr, u16)> {
        let key = r.object_key();
        let read = matches!(
            r.kind,
            Kind::Fetch { .. } | Kind::Stat { .. } | Kind::Head | Kind::Get { .. }
        );
        let write = is_routed_write(r.kind);
        if !(read || write) || (read && (self.overflow || self.is_written(key))) {
            return None;
        }
        self.owner(key)
    }

    /// Request `r` went to the owner at `now`.
    pub(super) fn sent(&mut self, r: &Request, now: u64) {
        let op = r.op as usize;
        self.sides[op] = Side::Cache {
            since: now,
            cut: false,
        };
        self.held[op] = Some(*r);
    }

    /// The deadline the owner has for request `r`, as a limit within the
    /// caller's own.
    pub(super) fn limit(&self, caller: Limit, now: u64) -> Limit {
        let ours = now.saturating_add(self.deadline_ns);
        Limit {
            attempts: 1,
            deadline_ns: Some(caller.deadline_ns.map_or(ours, |d| d.min(ours))),
        }
    }

    /// Cancel each read at an owner past its deadline, and each write not
    /// yet sent: it goes to the origin once it has ended. A `head`, a
    /// `get` and a `put` end at their deadline by themselves.
    pub(super) fn expire<IO: Io>(&mut self, io: &mut IO, now: u64) {
        for op in 0..self.sides.len() {
            let Side::Cache { since, cut: false } = self.sides[op] else {
                continue;
            };
            let late = now.saturating_sub(since) >= self.deadline_ns;
            let (read, write) = self.held[op].map_or((false, false), |r| {
                (
                    matches!(r.kind, Kind::Fetch { .. } | Kind::Stat { .. }),
                    matches!(r.kind, Kind::Store { .. } | Kind::Erase | Kind::Copy { .. }),
                )
            });
            let unsent = write && !self.s3.is_sent(op as u64);
            if late && (read || unsent) && self.s3.cancel(io, op as u64) {
                self.sides[op] = Side::Cache { since, cut: true };
            }
        }
    }

    /// Operation `op` at the owner ended with `outcome`: the request to
    /// send to the origin instead, if it is to go there.
    pub(super) fn ended(&mut self, op: u32, outcome: &Outcome, sent: bool) -> Option<Request> {
        let side = std::mem::replace(&mut self.sides[op as usize], Side::Origin);
        let r = self.held[op as usize].take()?;
        let Side::Cache { cut, .. } = side else {
            return None;
        };
        let read = matches!(
            r.kind,
            Kind::Fetch { .. } | Kind::Stat { .. } | Kind::Head | Kind::Get { .. }
        );
        let again = cut || elsewhere(outcome, read || !sent);
        if !again && !read && done(outcome) {
            // Written through its owner: the owner knows.
            self.unwrite(r.object_key());
        }
        again.then_some(r)
    }

    /// Operation `r` was submitted to the origin: keep it if it may mutate
    /// an object at its key, so its owner can be told once it completes.
    pub(super) fn origin_sent(&mut self, r: &Request) {
        if mutates_object(r.kind) {
            self.held[r.op as usize] = Some(*r);
        }
    }

    /// Operation `op` at the origin ended as `finished`: a write done there
    /// is kept for a notice.
    pub(super) fn origin_ended(&mut self, op: u32, finished: &Finished) {
        if let Some(r) = self.held.get_mut(op as usize).and_then(Option::take) {
            self.wrote_around(&r, finished);
        }
    }

    /// Whether operation `op` is at the owner.
    pub(super) fn at_cache(&self, op: usize) -> bool {
        matches!(self.sides.get(op), Some(Side::Cache { .. }))
    }

    /// A write of `r` at the origin ended with `outcome`: keep its key for a
    /// notice if it may have changed the object.
    fn wrote_around(&mut self, r: &Request, outcome: &Finished) {
        if !mutates_object(r.kind) {
            return;
        }
        let key = r.object_key();
        let Finished::Outcome(outcome) = outcome else {
            return;
        };
        if !may_have_changed(outcome) || self.is_written(key) {
            return;
        }
        match self.written.iter_mut().find(|w| w.is_none()) {
            Some(room) => {
                let mut written = Written {
                    key: [0; KEY_MAX],
                    len: key.len() as u16,
                    notice: None,
                };
                written.key[..key.len()].copy_from_slice(key);
                *room = Some(written);
            }
            None => self.overflow = true,
        }
    }

    fn is_written(&self, key: &[u8]) -> bool {
        self.written
            .iter()
            .flatten()
            .any(|w| &w.key[..usize::from(w.len)] == key)
    }

    fn unwrite(&mut self, key: &[u8]) {
        for w in self.written.iter_mut() {
            if w.is_some_and(|w| &w.key[..usize::from(w.len)] == key && w.notice.is_none()) {
                *w = None;
            }
        }
        self.overflow &= self.written.iter().any(Option::is_none) && self.overflow;
    }

    /// Send a notice of each key written at the origin not yet told, as
    /// far as the notices' operations go: from `first`, the cache store's
    /// operations past the callers'.
    pub(super) fn tell<IO: Io>(&mut self, io: &mut IO, first: u32) {
        for k in 0..self.written.len() {
            let Some(w) = self.written[k].filter(|w| w.notice.is_none()) else {
                continue;
            };
            let busy = |n: u32| self.written.iter().flatten().any(|o| o.notice == Some(n));
            let Some(n) = (0..NOTICES).find(|n| !busy(*n)) else {
                return;
            };
            let key = &w.key[..usize::from(w.len)];
            let Some(to) = self.owner(key) else {
                continue;
            };
            let Ok(key) = core::str::from_utf8(key) else {
                self.written[k] = None;
                continue;
            };
            self.s3.aim(Some(to));
            let call = Forward::new(Method::Post, key).with_query(b"x-longshore-notice");
            let limit = Limit {
                attempts: 1,
                deadline_ns: Some(io.now_ns().saturating_add(self.deadline_ns)),
            };
            if self
                .s3
                .forward(io, u64::from(first + n), &call, &Options::new(), limit)
                .is_ok()
            {
                if let Some(sent) = self.written[k].as_mut() {
                    sent.notice = Some(n);
                }
            }
        }
    }

    /// The notice of operation `n` ended with `outcome`: its key is told
    /// if the owner took it, and kept for the next round if not.
    pub(super) fn told(&mut self, n: u32, outcome: &Outcome) {
        let taken = matches!(outcome, Outcome::Report(r) if matches!(r.end, End::Answered(a) if a.status / 100 == 2));
        for w in self.written.iter_mut() {
            if w.is_some_and(|w| w.notice == Some(n)) {
                if taken {
                    *w = None;
                } else if let Some(w) = w.as_mut() {
                    w.notice = None;
                }
            }
        }
        if taken && self.written.iter().any(Option::is_none) {
            self.overflow = false;
        }
    }
}

/// Whether an operation that ended with `outcome` at the owner is one the
/// origin is to be asked instead: the owner could not take it, or did not
/// answer what it may be asked again (`again`: a read, or a write never
/// sent).
fn elsewhere(outcome: &Outcome, again: bool) -> bool {
    match outcome {
        Outcome::Fatal(Fatal::Status(503) | Fatal::RetriesExhausted | Fatal::NoAddress) => true,
        Outcome::Fatal(Fatal::Transport(_)) => again,
        Outcome::Report(r) => match r.end {
            End::NotSent(_) => true,
            End::Answered(a) => a.status == 503,
            End::Unknown(_) => again,
        },
        Outcome::Stored
        | Outcome::AlreadyExists { .. }
        | Outcome::Fetched { .. }
        | Outcome::Listed { .. }
        | Outcome::NotFound
        | Outcome::Erased
        | Outcome::Begun { .. }
        | Outcome::PartStored { .. }
        | Outcome::Aborted
        | Outcome::Stat(_)
        | Outcome::Copied
        | Outcome::ErasedMany { .. }
        | Outcome::Fatal(_) => false,
    }
}

/// Whether an operation that ended with `outcome` was done.
fn done(outcome: &Outcome) -> bool {
    match outcome {
        Outcome::Stored | Outcome::Erased | Outcome::AlreadyExists { .. } | Outcome::Copied => true,
        Outcome::Report(r) => matches!(r.end, End::Answered(a) if a.status / 100 == 2),
        Outcome::Fetched { .. }
        | Outcome::Listed { .. }
        | Outcome::NotFound
        | Outcome::Begun { .. }
        | Outcome::PartStored { .. }
        | Outcome::Aborted
        | Outcome::Stat(_)
        | Outcome::ErasedMany { .. }
        | Outcome::Fatal(_) => false,
    }
}

/// Whether requests of `kind` change the object at their key and may route
/// through the cache: a store, an erase, a plain `put` without Object Lock
/// headers, and a copy (its destination).
fn is_routed_write(kind: Kind) -> bool {
    match kind {
        Kind::Store { .. } | Kind::Erase | Kind::Copy { .. } => true,
        Kind::Put { options } => {
            let lock = options.object_lock();
            lock.retention().is_none() && lock.legal_hold().is_none()
        }
        Kind::Fetch { .. }
        | Kind::Begin { .. }
        | Kind::Part { .. }
        | Kind::Complete
        | Kind::Abort
        | Kind::Head
        | Kind::Get { .. }
        | Kind::GetPart { .. }
        | Kind::Stat { .. }
        | Kind::List { .. }
        | Kind::GetObjectLockConfiguration
        | Kind::PutObjectLockConfiguration
        | Kind::GetObjectRetention
        | Kind::PutObjectRetention { .. }
        | Kind::GetObjectLegalHold
        | Kind::PutObjectLegalHold
        | Kind::EraseVersion { .. } => false,
    }
}

/// Whether requests of `kind` mutate the object or its lock headers at
/// `Request::object_key` and therefore must invalidate the key's cache owner
/// when executed at the origin.
fn mutates_object(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Store { .. }
            | Kind::Erase
            | Kind::Copy { .. }
            | Kind::Put { .. }
            | Kind::PutObjectRetention { .. }
            | Kind::PutObjectLegalHold
            | Kind::EraseVersion { .. }
    )
}

/// Whether a write at the origin that ended with `outcome` may have
/// changed its object: done, or sent and not refused. A write whose
/// answer was lost may have landed, so its owner must hear of it too.
fn may_have_changed(outcome: &Outcome) -> bool {
    match outcome {
        Outcome::Fatal(Fatal::Status(status)) => *status >= 500,
        Outcome::Fatal(Fatal::NoAddress) | Outcome::NotFound => false,
        Outcome::Fatal(_) => true,
        Outcome::Report(r) => match r.end {
            End::Answered(a) => a.status / 100 == 2 || a.status >= 500,
            End::NotSent(_) => false,
            End::Unknown(_) => true,
        },
        Outcome::Stored
        | Outcome::AlreadyExists { .. }
        | Outcome::Fetched { .. }
        | Outcome::Listed { .. }
        | Outcome::Erased
        | Outcome::Begun { .. }
        | Outcome::PartStored { .. }
        | Outcome::Aborted
        | Outcome::Stat(_)
        | Outcome::Copied
        | Outcome::ErasedMany { .. } => done(outcome),
    }
}
