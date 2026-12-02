// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Starting a fetch: now, if fewer are in flight than the fills are
//! planned for and none waits; else in its turn.
//!
//! The number in flight is bounded so that a burst of misses does not
//! become a burst at the origin. A fetch past it waits in the order it
//! came, takes no chunk and sends nothing until its turn, and is
//! answered like any other; its requests wait on its claim meanwhile,
//! and later ones for the same block or path join them. The room to
//! wait is bounded too: past it a request is refused, and can be told
//! to come again.

use super::claims::{Claim, Failure, Outcome};
use super::fills::{Fills, Kind, Leg, Stage, NONE};
use super::parts::{FillError, Parts};
use crate::store::{Path, Placement};
use longshore_common::io::Io;
use longshore_s3::report::{ETag, Expect, Limit};

impl Fills {
    /// Start what waits, in the order it came, while fewer fetches are
    /// in flight than the fills are planned for; and ask a second time
    /// for each block that has been in flight longer than fetches
    /// lately took. Called once a turn of the caller's loop, after the
    /// operations that ended were handed to [`Fills::on_done`].
    pub fn poll<IO: Io, P: Placement>(&mut self, on: &mut Parts<'_, IO, P>) {
        while self.flying < self.sizes.fills {
            let Some(at) = self.dequeue() else {
                break;
            };
            let Err(why) = self.begin(on, at) else {
                continue;
            };
            // It is answered as a fetch that ran and gave nothing.
            let failure = match why {
                FillError::Stale => Failure::Changed,
                FillError::Chunk => Failure::Unkept,
                FillError::Key
                | FillError::Origin
                | FillError::NoSuchBlock
                | FillError::Fills
                | FillError::Waiters
                | FillError::Buffer
                | FillError::Refused(_) => Failure::Transport,
            };
            let outcome = Outcome::Failed(failure);
            let _: bool = self.claims.end(self.slots[at].claim, outcome);
            self.counts.ended(outcome);
            self.vacate(at);
        }
        self.race(on);
    }

    /// A fetch of `path`, of kind `kind`, that the requests of `claim`
    /// wait for: it is sent now, or waits its turn. Refused if it would
    /// have to wait and there is no room.
    pub(super) fn admit<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        path: Path<'_>,
        claim: Claim,
        kind: Kind,
    ) -> Result<(), FillError> {
        // None overtakes one that waits.
        let now = self.queued == 0 && self.flying < self.sizes.fills;
        if !now && self.queued >= self.sizes.room {
            return Err(FillError::Fills);
        }
        // There is a place for each in flight, each that waits, and each
        // second request that outlives its fetch.
        let at = self.free as usize;
        let Some(slot) = self.slots.get_mut(at) else {
            return Err(FillError::Fills);
        };
        self.free = slot.next;
        (slot.stage, slot.claim, slot.kind) = (Stage::Waiting, claim, kind);
        (slot.origin, slot.key_len) = (path.origin(), path.key().len() as u32);
        (slot.before, slot.next) = (NONE, NONE);
        let from = at * self.sizes.key_max as usize;
        self.keys[from..from + path.key().len()].copy_from_slice(path.key());
        if !now {
            self.enqueue(at);
            self.counts.waited += 1;
            return Ok(());
        }
        let begun = self.begin(on, at);
        if begun.is_err() {
            self.vacate(at);
        }
        begun
    }

    /// Send the first request of the fetch in slot `at`, which is not
    /// in flight: it is, if the request was taken.
    fn begin<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        at: usize,
    ) -> Result<(), FillError> {
        self.send(on, at, 0)?;
        self.slots[at].stage = Stage::Running;
        self.flying += 1;
        match self.slots[at].kind {
            Kind::Block { .. } => {
                self.counts.blocks += 1;
                self.age(at);
            }
            Kind::Sight => self.counts.sights += 1,
            Kind::Confirm { .. } => self.counts.confirms += 1,
        }
        Ok(())
    }

    /// Send request `leg` of the fetch in slot `at` to its origin: the
    /// first, or the second of a slow one. A block's lands in a chunk
    /// taken from the cache's store now, and names the version, which
    /// the path must still be at.
    pub(super) fn send<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        at: usize,
        leg: usize,
    ) -> Result<(), FillError> {
        let (slot, path) = (self.slots[at], self.path(at));
        let key = self.key_of(path)?;
        // Wrapping, as `on_done` takes it apart: a base near the top of
        // the numbers is a base all the same.
        let token = self
            .sizes
            .token_base
            .wrapping_add(2 * at as u64 + leg as u64);
        let within = self.sizes.within_ns;
        let deadline = (within != 0).then(|| on.io.now_ns().saturating_add(within));
        let limit = Limit::new(self.sizes.attempts, deadline);
        let s3 = on.s3.get_mut(usize::from(slot.origin));
        let s3 = s3.ok_or(FillError::Origin)?;
        let chunk = match slot.kind {
            Kind::Sight => {
                s3.head(on.io, token, key, &Expect::default(), limit)
                    .map_err(FillError::Refused)?;
                None
            }
            // Asked without a condition: the answer to a HEAD has no
            // body to spare, and its ETag and size say whether the
            // version is current. One of another ETag is the new object.
            // A path that left the version while the question waited is
            // asked about as it is known now: its requests came before.
            Kind::Confirm { .. } => {
                let _: crate::store::Known<'_> = on.store.known(path).ok_or(FillError::Stale)?;
                s3.head(on.io, token, key, &Expect::default(), limit)
                    .map_err(FillError::Refused)?;
                None
            }
            Kind::Block { version, asked, .. } => {
                let same = |known: &crate::store::Known<'_>| known.version() == version;
                let known = on.store.known(path).filter(same);
                // A fetch that named no version could be answered with
                // another: none is sent without. The store keeps no ETag
                // that is none.
                let etag = known.and_then(|known| ETag::new(known.etag()));
                let expect = Expect::default().with_etag(Some(etag.ok_or(FillError::Stale)?));
                // A deliberate bug the exploration of fills must find: a
                // fetch that names no version.
                #[cfg(longshore_mutant = "cache_fill_without_if_match")]
                let expect = Expect::default().with_etag(expect.etag().filter(|_| false));
                let chunk = on.store.take(on.x).ok_or(FillError::Chunk)?;
                // A block that is the whole object is asked for without
                // a range: the origin's checksum of the object comes
                // with it.
                let last = asked.first + u64::from(asked.len) - 1;
                let range = (!asked.whole).then_some((asked.first, last));
                let sent = s3.get(on.io, token, key, range, &expect, chunk.buf(), limit);
                if let Err(why) = sent {
                    let _: bool = on.store.release(on.x, chunk);
                    return Err(FillError::Refused(why));
                }
                Some(chunk)
            }
        };
        let since = on.io.now_ns();
        self.slots[at].legs[leg] = Some(Leg { chunk, since });
        Ok(())
    }

    /// The fetch in slot `at` is no more: its slot is free.
    pub(super) fn vacate(&mut self, at: usize) {
        let slot = &mut self.slots[at];
        (slot.stage, slot.legs, slot.young) = (Stage::Free, [None; 2], false);
        slot.spoiled = false;
        (slot.key_len, slot.before, slot.next) = (0, NONE, self.free);
        self.free = at as u32;
    }

    /// The fetch in slot `at` waits behind those that wait.
    fn enqueue(&mut self, at: usize) {
        match self.room.1 {
            NONE => self.room.0 = at as u32,
            last => self.slots[last as usize].next = at as u32,
        }
        self.room.1 = at as u32;
        self.queued += 1;
    }

    /// The fetch that has waited longest, if one waits: it waits no
    /// more.
    fn dequeue(&mut self) -> Option<usize> {
        let at = self.room.0 as usize;
        let slot = self.slots.get_mut(at)?;
        self.room.0 = core::mem::replace(&mut slot.next, NONE);
        if self.room.0 == NONE {
            self.room.1 = NONE;
        }
        self.queued -= 1;
        Some(at)
    }
}
