// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Fetches: for each, what it is of, the claim its requests wait on, and
//! for a block the chunk it lands in.
//!
//! A block is fetched through the origin's store on the same backend,
//! with one GET of exactly its bytes that names the version by its
//! ETag, into a memory chunk taken from the cache's store: the chunk it
//! is served from once it is entered. A path the cache does not know is
//! asked about first, with one HEAD, and no block of it is fetched
//! before the answer says which object is there.
//!
//! As many fetches are in flight as the fills are planned for. One more
//! waits its turn, in the order it came, if they are planned with room
//! to wait (`start`); and a fetch of a block that runs longer than
//! fetches lately did is asked a second time, beside that number
//! (`race`).
//!
//! The table is of fixed size, made once. A request to the origin keeps
//! its place, its chunk and its path's key until the origin's store
//! says how it ended: nothing can stop it sooner, and nothing else may
//! write the chunk while it runs.

use super::claims::{Claim, ClaimError, Claimed, Claims, Failure, Outcome, Waiter};
use super::counts::FillCounts;
use super::judge::Asked;
use super::parts::{FillError, Parts};
use super::race::Times;
use super::sizes::FillSizes;
use crate::store::{block_count, block_len, Path, Placement, Version};
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;

/// No slot: the end of a list.
pub(super) const NONE: u32 = u32::MAX;

/// A request may wait for the answer of a question about a path sent at
/// any time ([`Fills::sight_from`], [`Fills::confirm_from`]).
pub const ANY_SENT: u64 = 0;
/// A request may wait for the answer of no question about a path already
/// sent: only of one that waits its turn, and is sent after it came.
pub const NONE_SENT: u64 = u64::MAX;

/// What a fetch is of.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) enum Kind {
    /// A block of a version.
    Block {
        version: Version,
        block: u32,
        asked: Asked,
    },
    /// The first sight of a path.
    Sight,
    /// A question whether a path is still at a version.
    Confirm { version: Version },
}

/// How far a fetch is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) enum Stage {
    Free,
    /// It waits for one in flight to end.
    Waiting,
    /// It is in flight, and its requests wait.
    Running,
    /// Its requests are answered: of two requests to the origin, the one
    /// that did not answer them is still in flight.
    Late,
}

/// One request to the origin in flight.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) struct Leg {
    /// The chunk it lands in, for a block.
    pub(super) chunk: Option<Extent>,
    /// When it was sent, on the backend's clock.
    pub(super) since: u64,
}

#[derive(Clone, Copy, Debug, Hash)]
pub(super) struct Slot {
    pub(super) stage: Stage,
    pub(super) claim: Claim,
    pub(super) kind: Kind,
    /// Its requests to the origin in flight: the first, and the second
    /// of a slow one.
    pub(super) legs: [Option<Leg>; 2],
    /// Whether it is among those that may be asked a second time.
    pub(super) young: bool,
    /// A first sight in flight when a write of its path was answered:
    /// what it brings is of the object before the write, and is not
    /// kept ([`Fills::spoil`]).
    pub(super) spoiled: bool,
    /// The path the fetch is of: its origin, and how long its key is.
    pub(super) origin: u16,
    pub(super) key_len: u32,
    /// Its neighbours in the list it is in: of the free, of those that
    /// wait, or of those that may be asked a second time.
    pub(super) before: u32,
    pub(super) next: u32,
}

/// The fetches of a cache, and the requests that wait for them. See the
/// [module](super).
pub struct Fills {
    pub(super) sizes: FillSizes,
    pub(super) claims: Claims,
    pub(super) slots: Box<[Slot]>,
    /// The key of each slot's path: `key_max` bytes a slot.
    pub(super) keys: Box<[u8]>,
    /// The first of the free slots.
    pub(super) free: u32,
    /// Those that wait, in the order they came: the first and the last.
    pub(super) room: (u32, u32),
    /// Blocks in flight that were asked for once, the one longest in
    /// flight first: the first and the last.
    pub(super) young: (u32, u32),
    /// Fetches in flight whose requests wait; fetches that wait; and
    /// requests to the origin beside the first of each fetch in flight.
    pub(super) flying: u32,
    pub(super) queued: u32,
    pub(super) extras: u32,
    pub(super) times: Times,
    pub(super) counts: FillCounts,
}

impl Fills {
    /// The fills `sizes` plans. Allocates everything they will use.
    #[must_use]
    pub fn new(sizes: FillSizes) -> Fills {
        let sizes = FillSizes {
            fills: sizes.fills.max(1),
            ..sizes
        };
        let (slots, pending) = (sizes.slots(), sizes.fills.saturating_add(sizes.room));
        let slot = |at: u32| Slot {
            stage: Stage::Free,
            claim: Claim {
                slot: NONE,
                generation: 0,
            },
            kind: Kind::Sight,
            legs: [None; 2],
            young: false,
            spoiled: false,
            origin: 0,
            key_len: 0,
            before: NONE,
            next: if at + 1 < slots { at + 1 } else { NONE },
        };
        Fills {
            sizes,
            // A fetch that ended keeps its claim until its answers are
            // taken: there is room for as many of those as of fetches
            // whose requests wait.
            claims: Claims::new(pending.saturating_mul(2), sizes.waiters, sizes.seed),
            slots: (0..slots).map(slot).collect(),
            keys: vec![0; slots as usize * sizes.key_max as usize].into_boxed_slice(),
            free: 0,
            room: (NONE, NONE),
            young: (NONE, NONE),
            flying: 0,
            queued: 0,
            extras: 0,
            times: Times::new(),
            counts: FillCounts::default(),
        }
    }

    /// What the fills were planned with.
    #[must_use]
    pub const fn sizes(&self) -> FillSizes {
        self.sizes
    }

    /// The fills' counts since they were built.
    #[must_use]
    pub const fn counts(&self) -> FillCounts {
        self.counts
    }

    /// Fetches in flight whose requests wait: never more than the fills
    /// are planned for.
    #[must_use]
    pub const fn in_flight(&self) -> u32 {
        self.flying
    }

    /// Fetches that wait for one in flight to end.
    #[must_use]
    pub const fn queued(&self) -> u32 {
        self.queued
    }

    /// Requests to the origin in flight beside the first of each fetch:
    /// the second of a slow one, or the one of two that its fetch did
    /// not wait for.
    #[must_use]
    pub const fn racing(&self) -> u32 {
        self.extras
    }

    /// How long a fetch of a block runs before it is asked a second
    /// time: the cache's own choice, from its latest fetches.
    #[must_use]
    pub const fn race_after_ns(&self) -> u64 {
        self.times.delay()
    }

    /// Requests that wait for a fetch, or for their answer to be taken.
    #[must_use]
    pub const fn waiting(&self) -> u32 {
        self.claims.waiting()
    }

    /// Whether nothing is in flight or waits, and no answer waits to be
    /// taken. A fetch that ended, and whose last request left after
    /// that, counts until [`Fills::next_answer`] has been asked once
    /// more.
    #[must_use]
    pub const fn at_rest(&self) -> bool {
        self.flying == 0 && self.extras == 0 && self.claims.at_rest()
    }

    /// The chunks requests in flight land in: each is held by the fills
    /// until its request has ended.
    pub fn held(&self) -> impl Iterator<Item = Extent> + '_ {
        let legs = self.slots.iter().flat_map(|slot| slot.legs);
        legs.filter_map(|leg| leg.and_then(|leg| leg.chunk))
    }

    /// The next answer: a request, as its caller numbered it, and how
    /// the fetch it waited for ended. Fetches in the order they ended,
    /// and of each the requests in the order they came. `None` when
    /// every answer is taken.
    pub fn next_answer(&mut self) -> Option<(u64, Outcome)> {
        self.claims.next_answer()
    }

    /// The request at `waiter` waits no more, its connection closed: it
    /// is not answered, and the fetch goes on. `false`, and nothing
    /// changed, if `waiter` is not a request that waits.
    pub fn leave(&mut self, waiter: Waiter) -> bool {
        self.claims.leave(waiter)
    }

    /// The request `tag` needs block `block` of `version` of `path`,
    /// which no tier holds: it waits for the one fetch of it, and is
    /// answered through [`Fills::next_answer`]. If none is in flight or
    /// waiting, one is started, or waits its turn.
    pub fn want<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        path: Path<'_>,
        (version, block): (Version, u32),
        tag: u64,
    ) -> Result<Waiter, FillError> {
        let _: &str = self.key_of(path)?;
        let s3 = on.s3.get(usize::from(path.origin()));
        let buffer = s3.ok_or(FillError::Origin)?.buffer_size();
        let at = |known: &crate::store::Known<'_>| known.version() == version;
        let known = on.store.known(path).filter(at).ok_or(FillError::Stale)?;
        let (size, each) = (known.size(), on.store.config().block());
        if buffer > each {
            return Err(FillError::Buffer);
        }
        if u64::from(block) >= block_count(size, each) {
            return Err(FillError::NoSuchBlock);
        }
        let (claim, waiter) = match self.claims.claim(version, block, tag).map_err(refused)? {
            Claimed::Wait(_, waiter) => return Ok(waiter),
            Claimed::Fetch(claim, waiter) => (claim, waiter),
        };
        let asked = Asked {
            first: u64::from(block) * u64::from(each),
            len: block_len(size, each, u64::from(block)),
            size,
            whole: size <= u64::from(each),
        };
        let kind = Kind::Block {
            version,
            block,
            asked,
        };
        match self.admit(on, path, claim, kind) {
            Ok(()) => Ok(waiter),
            Err(why) => Err(self.unclaim(claim, waiter, why)),
        }
    }

    /// The request `tag` needs to know which object is at `path`, which
    /// the cache does not know, or knows no longer: it waits for the
    /// question to the origin in flight or waiting, and is answered
    /// through [`Fills::next_answer`]. If none is, one is asked, or
    /// waits its turn. Answered well, the cache's store knows the path,
    /// and the request looks again. [`Fills::sight_from`] with
    /// [`ANY_SENT`].
    pub fn sight<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        path: Path<'_>,
        tag: u64,
    ) -> Result<Waiter, FillError> {
        self.ask(on, path, Kind::Sight, (tag, ANY_SENT))
    }

    /// As [`Fills::sight`], waiting only for a question sent at or after
    /// `sent_from` on the backend's clock, or for one that waits its
    /// turn: else one is asked for it.
    pub fn sight_from<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        path: Path<'_>,
        tag: u64,
        sent_from: u64,
    ) -> Result<Waiter, FillError> {
        self.ask(on, path, Kind::Sight, (tag, sent_from))
    }

    /// The request `tag` waits for a question of kind `kind` about
    /// `path`, which is of no block, that waits its turn or was sent at
    /// or after `sent_from`: one is asked if none is, or waits its turn.
    pub(super) fn ask<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        path: Path<'_>,
        kind: Kind,
        (tag, sent_from): (u64, u64),
    ) -> Result<Waiter, FillError> {
        let _: &str = self.key_of(path)?;
        if on.s3.get(usize::from(path.origin())).is_none() {
            return Err(FillError::Origin);
        }
        if let Some(claim) = self.asking(path, kind, sent_from) {
            return self.claims.join(claim, tag).map_err(refused);
        }
        let (claim, waiter) = self.claims.open(tag).map_err(refused)?;
        match self.admit(on, path, claim, kind) {
            Ok(()) => Ok(waiter),
            Err(why) => Err(self.unclaim(claim, waiter, why)),
        }
    }

    /// The key of `path`, as the origin's store takes it.
    pub(super) fn key_of<'p>(&self, path: Path<'p>) -> Result<&'p str, FillError> {
        let key = path.key();
        if key.is_empty() || key.len() > self.sizes.key_max as usize {
            return Err(FillError::Key);
        }
        core::str::from_utf8(key).map_err(|_| FillError::Key)
    }

    /// The claim of the question of kind `kind` about `path` that waits
    /// its turn, or is in flight, sent at or after `sent_from`, and not
    /// spoiled.
    fn asking(&self, path: Path<'_>, kind: Kind, sent_from: u64) -> Option<Claim> {
        let mut slots = self.slots.iter().enumerate();
        slots.find_map(|(at, slot)| {
            let sent = |leg: Option<Leg>| leg.is_some_and(|leg| leg.since >= sent_from);
            let joins = match slot.stage {
                Stage::Waiting => true,
                Stage::Running => !slot.spoiled && sent(slot.legs[0]),
                Stage::Free | Stage::Late => false,
            };
            (joins && slot.kind == kind && self.path(at) == path).then_some(slot.claim)
        })
    }

    /// The path the fetch in slot `at` is of.
    pub(super) fn path(&self, at: usize) -> Path<'_> {
        let slot = &self.slots[at];
        let from = at * self.sizes.key_max as usize;
        Path::new(slot.origin, &self.keys[from..from + slot.key_len as usize])
    }

    /// The fetch `claim` was made for was not asked for: the claim is
    /// given back, and the request that made it does not wait. `why`,
    /// for the caller to return.
    fn unclaim(&mut self, claim: Claim, waiter: Waiter, why: FillError) -> FillError {
        let _: bool = self.claims.leave(waiter);
        let _: bool = self.claims.end(claim, Outcome::Failed(Failure::Transport));
        why
    }
}

/// Why the claims took no request, as the fills say it.
const fn refused(why: ClaimError) -> FillError {
    match why {
        ClaimError::Claims | ClaimError::Ended => FillError::Fills,
        ClaimError::Waiters => FillError::Waiters,
        ClaimError::Block => FillError::NoSuchBlock,
    }
}
