// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Fetches in flight: for each, what it is of, the claim its requests
//! wait on, and for a block the chunk it lands in.
//!
//! A block is fetched through the origin's store on the same backend,
//! with one GET of exactly its bytes that names the version by its
//! ETag, into a memory chunk taken from the cache's store: the chunk it
//! is served from once it is entered. A path the cache does not know is
//! asked about first, with one HEAD, and no block of it is fetched
//! before the answer says which object is there.
//!
//! The table is of fixed size, made once. A fetch keeps its place, its
//! chunk and its path's key until the origin's store says how it ended:
//! nothing can stop it sooner, and nothing else may write the chunk
//! while it runs.

use super::claims::{Claim, ClaimError, Claimed, Claims, Failure, Outcome, Waiter};
use super::counts::FillCounts;
use super::judge::Asked;
use super::sizes::FillSizes;
use crate::store::{block_count, block_len, Path, Placement, Store, Version};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::Io;
use longshore_s3::report::{ETag, Expect, Limit};
use longshore_s3::s3::{SubmitError, S3};

/// No slot: the end of the list of free ones.
pub(super) const NONE: u32 = u32::MAX;

/// What a fetch works on: the backend, the cache's store with the holds
/// on its chunks, and the origin's store on the same backend.
pub struct Parts<'a, IO: Io, P: Placement> {
    pub(super) io: &'a mut IO,
    pub(super) x: &'a mut Extents,
    pub(super) store: &'a mut Store<P>,
    pub(super) s3: &'a mut S3,
}

impl<'a, IO: Io, P: Placement> Parts<'a, IO, P> {
    /// The backend `io`, the cache's `store` with the holds `x` on its
    /// chunks, and the store `s3` of the origin the fetch is of.
    pub const fn new(
        io: &'a mut IO,
        x: &'a mut Extents,
        store: &'a mut Store<P>,
        s3: &'a mut S3,
    ) -> Parts<'a, IO, P> {
        Parts { io, x, store, s3 }
    }
}

/// Why a fetch was not asked for. Nothing was sent, and nobody waits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FillError {
    /// The key is empty, longer than the fills keep, or not UTF-8. One
    /// that only the origin's store finds too long, once it is encoded,
    /// is refused by it ([`FillError::Refused`]).
    Key,
    /// The path is not known, or is at another version than the one
    /// named: the object changed or was forgotten. The request looks
    /// again.
    Stale,
    /// The version has no such block.
    NoSuchBlock,
    /// As many fetches are in flight as the fills are planned for, or as
    /// many again have ended with answers still to be taken.
    Fills,
    /// As many requests wait as the fills are planned for.
    Waiters,
    /// The cache's store had no chunk to fetch into: every one is being
    /// read or written. The block is served without being cached.
    Chunk,
    /// The origin's store receives bodies longer than a block, and is
    /// told no other length of a chunk: a fetch could be written past
    /// its own. A store that fills a cache is configured with a buffer
    /// size of at most the cache's block.
    Buffer,
    /// The origin's store took no request, and why: it has as many in
    /// progress as it takes, or the key or the version's ETag is one it
    /// cannot send.
    Refused(SubmitError),
}

/// What a place in the table holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub(super) enum Fetch {
    Free,
    /// A block of a version, on its way into `chunk`.
    Block {
        claim: Claim,
        version: Version,
        block: u32,
        chunk: Extent,
        asked: Asked,
    },
    /// The first sight of a path.
    Sight {
        claim: Claim,
    },
}

#[derive(Clone, Copy, Debug, Hash)]
pub(super) struct Slot {
    pub(super) fetch: Fetch,
    /// The path the fetch is of: its origin, and how long its key is.
    pub(super) origin: u16,
    pub(super) key_len: u32,
    /// The next of the free slots.
    pub(super) next: u32,
}

/// The fetches of a cache in flight, and the requests that wait for
/// them. See the [module](super).
pub struct Fills {
    pub(super) sizes: FillSizes,
    pub(super) claims: Claims,
    pub(super) slots: Box<[Slot]>,
    /// The key of each slot's path: `key_max` bytes a slot.
    pub(super) keys: Box<[u8]>,
    /// The first of the free slots.
    pub(super) free: u32,
    pub(super) flying: u32,
    pub(super) counts: FillCounts,
}

impl Fills {
    /// The fills `sizes` plans. Allocates everything they will use.
    #[must_use]
    pub fn new(sizes: FillSizes) -> Fills {
        let fills = sizes.fills.max(1);
        let sizes = FillSizes { fills, ..sizes };
        let slot = |at: u32| Slot {
            fetch: Fetch::Free,
            origin: 0,
            key_len: 0,
            next: if at + 1 < fills { at + 1 } else { NONE },
        };
        Fills {
            sizes,
            // A fetch that ended keeps its claim until its answers are
            // taken: there is room for as many of those as of fetches.
            claims: Claims::new(fills.saturating_mul(2), sizes.waiters, sizes.seed),
            slots: (0..fills).map(slot).collect(),
            keys: vec![0; fills as usize * sizes.key_max as usize].into_boxed_slice(),
            free: 0,
            flying: 0,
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

    /// Fetches in flight.
    #[must_use]
    pub const fn in_flight(&self) -> u32 {
        self.flying
    }

    /// Requests that wait for a fetch, or for their answer to be taken.
    #[must_use]
    pub const fn waiting(&self) -> u32 {
        self.claims.waiting()
    }

    /// Whether nothing is in flight and no answer waits to be taken. A
    /// fetch that ended, and whose last request left after that, counts
    /// until [`Fills::next_answer`] has been asked once more.
    #[must_use]
    pub const fn at_rest(&self) -> bool {
        self.flying == 0 && self.claims.at_rest()
    }

    /// The chunks fetches in flight land in: each is held by its fetch
    /// until the fetch has ended.
    pub fn held(&self) -> impl Iterator<Item = Extent> + '_ {
        self.slots.iter().filter_map(|slot| match slot.fetch {
            Fetch::Block { chunk, .. } => Some(chunk),
            Fetch::Free | Fetch::Sight { .. } => None,
        })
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
    /// which no tier holds: it waits for the one fetch of it, which is
    /// started if none is in flight, and is answered through
    /// [`Fills::next_answer`]. `on` has the store of the path's origin.
    pub fn want<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        path: Path<'_>,
        (version, block): (Version, u32),
        tag: u64,
    ) -> Result<Waiter, FillError> {
        let key = self.key_of(path)?;
        let at = |known: &crate::store::Known<'_>| known.version() == version;
        let known = on.store.known(path).filter(at).ok_or(FillError::Stale)?;
        let (size, each) = (known.size(), on.store.config().block());
        if on.s3.buffer_size() > each {
            return Err(FillError::Buffer);
        }
        if u64::from(block) >= block_count(size, each) {
            return Err(FillError::NoSuchBlock);
        }
        // A fetch that named no version could be answered with another:
        // none is sent without. The store keeps no ETag that is none.
        let etag = ETag::new(known.etag()).ok_or(FillError::Stale)?;
        let (claim, waiter) = match self.claims.claim(version, block, tag).map_err(refused)? {
            Claimed::Wait(_, waiter) => return Ok(waiter),
            Claimed::Fetch(claim, waiter) => (claim, waiter),
        };
        if self.free == NONE {
            return Err(self.unclaim(claim, waiter, FillError::Fills));
        }
        let Some(chunk) = on.store.take(on.x) else {
            return Err(self.unclaim(claim, waiter, FillError::Chunk));
        };
        let asked = Asked {
            first: u64::from(block) * u64::from(each),
            len: block_len(size, each, u64::from(block)),
            size,
            whole: size <= u64::from(each),
        };
        // A block that is the whole object is asked for without a range:
        // the origin's checksum of the object comes with it.
        let last = asked.first + u64::from(asked.len) - 1;
        let range = (!asked.whole).then_some((asked.first, last));
        let expect = Expect::default().with_etag(Some(etag));
        let (token, limit) = (self.token(), self.limit(on.io));
        if let Err(why) = on
            .s3
            .get(on.io, token, key, range, &expect, chunk.buf(), limit)
        {
            let _: bool = on.store.release(on.x, chunk);
            return Err(self.unclaim(claim, waiter, FillError::Refused(why)));
        }
        let fetch = Fetch::Block {
            claim,
            version,
            block,
            chunk,
            asked,
        };
        self.occupy(path, fetch);
        self.counts.blocks += 1;
        Ok(waiter)
    }

    /// The request `tag` needs to know which object is at `path`, which
    /// the cache does not know, or knows no longer: it waits for the one
    /// question to the origin, which is asked if none is in flight, and
    /// is answered through [`Fills::next_answer`]. Answered well, the
    /// cache's store knows the path, and the request looks again.
    pub fn sight<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        path: Path<'_>,
        tag: u64,
    ) -> Result<Waiter, FillError> {
        let key = self.key_of(path)?;
        if let Some(claim) = self.sighting(path) {
            return self.claims.join(claim, tag).map_err(refused);
        }
        if self.free == NONE {
            return Err(FillError::Fills);
        }
        let (claim, waiter) = self.claims.open(tag).map_err(refused)?;
        let (token, limit) = (self.token(), self.limit(on.io));
        if let Err(why) = on.s3.head(on.io, token, key, &Expect::default(), limit) {
            return Err(self.unclaim(claim, waiter, FillError::Refused(why)));
        }
        self.occupy(path, Fetch::Sight { claim });
        self.counts.sights += 1;
        Ok(waiter)
    }

    /// The key of `path`, as the origin's store takes it.
    fn key_of<'p>(&self, path: Path<'p>) -> Result<&'p str, FillError> {
        let key = path.key();
        if key.is_empty() || key.len() > self.sizes.key_max as usize {
            return Err(FillError::Key);
        }
        core::str::from_utf8(key).map_err(|_| FillError::Key)
    }

    /// The claim of the first sight of `path` that is in flight.
    fn sighting(&self, path: Path<'_>) -> Option<Claim> {
        let mut slots = self.slots.iter().enumerate();
        slots.find_map(|(at, slot)| match slot.fetch {
            Fetch::Sight { claim } if self.path(at) == path => Some(claim),
            Fetch::Sight { .. } | Fetch::Free | Fetch::Block { .. } => None,
        })
    }

    /// The path the fetch in slot `at` is of.
    pub(super) fn path(&self, at: usize) -> Path<'_> {
        let slot = &self.slots[at];
        let from = at * self.sizes.key_max as usize;
        Path::new(slot.origin, &self.keys[from..from + slot.key_len as usize])
    }

    /// The token of the fetch the first free slot would hold.
    const fn token(&self) -> u64 {
        self.sizes.token_base + self.free as u64
    }

    /// How far a fetch asked for now may go.
    fn limit<IO: Io>(&self, io: &IO) -> Limit {
        let within = self.sizes.within_ns;
        let deadline = (within != 0).then(|| io.now_ns().saturating_add(within));
        Limit::new(self.sizes.attempts, deadline)
    }

    /// The fetch `fetch` of `path` is in flight: it has the first free
    /// slot, which there is.
    fn occupy(&mut self, path: Path<'_>, fetch: Fetch) {
        let at = self.free as usize;
        let from = at * self.sizes.key_max as usize;
        self.keys[from..from + path.key().len()].copy_from_slice(path.key());
        let slot = &mut self.slots[at];
        self.free = slot.next;
        (slot.fetch, slot.origin, slot.next) = (fetch, path.origin(), NONE);
        slot.key_len = path.key().len() as u32;
        self.flying += 1;
    }

    /// The fetch `claim` was made for did not start: the claim is given
    /// back, and the request that made it does not wait. `why`, for the
    /// caller to return.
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
