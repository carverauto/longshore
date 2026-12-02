// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A fetch that ended: its answer judged, the block entered or the path
//! learned, and everyone who waited answered.
//!
//! What the origin says of the object decides what the cache keeps of
//! it. An answer that the object is another version than the fetch
//! named, or that none is there, makes the cache forget the path and
//! all it holds of it, if it still knows the path as the fetch did. A
//! block is entered under the version its fetch named, and only while
//! the path is at that version: so no block of one version is ever
//! found under another. A sight keeps, with the object it learns, every
//! line of the answer that describes it, whole or not at all.

use super::claims::{Failure, Outcome};
use super::confirm::confirm_ended;
use super::fills::{Fills, Kind, Stage};
use super::judge::{self, Asked, Sight, Verdict};
use super::parts::Parts;
use crate::heads;
use crate::store::{Path, Placement, StoreError, Version};
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_s3::report::Answer;
use longshore_s3::s3::{Done, SaidHead, S3};

impl Fills {
    /// An operation of an origin's store ended. `false` if it was not a
    /// request of these fills. Else it is judged: its block is in the
    /// cache's store or its path known there, or not. If its fetch has
    /// requests waiting, each has an answer to be taken, unless this was
    /// one of two requests to the origin, gave nothing, and the other
    /// may still bring the block.
    pub fn on_done<IO: Io, P: Placement>(&mut self, on: &mut Parts<'_, IO, P>, done: Done) -> bool {
        let token = done.token().wrapping_sub(self.sizes.token_base);
        let leg = usize::from(!token.is_multiple_of(2));
        let at = usize::try_from(token / 2).ok();
        let Some(at) = at.filter(|at| *at < self.slots.len()) else {
            return false;
        };
        let slot = self.slots[at];
        let Some(flown) = slot.legs[leg] else {
            return false;
        };
        let answer = judge::answered(&done.outcome());
        let outcome = match (slot.kind, flown.chunk) {
            (
                Kind::Block {
                    version,
                    block,
                    asked,
                },
                Some(chunk),
            ) => {
                let of = (self.path(at), version, block);
                let outcome = block_ended(on, of, (chunk, asked), answer.as_ref());
                let _: bool = on.store.release(on.x, chunk);
                if outcome == Outcome::Filled {
                    let took = on.io.now_ns().saturating_sub(flown.since);
                    self.times.record(took);
                }
                outcome
            }
            // Of the object before a write the cache answered since.
            (Kind::Sight, _) if slot.spoiled => Outcome::Failed(Failure::Changed),
            (Kind::Sight, _) => sight_ended(on, self.path(at), flown.since, answer.as_ref()),
            (Kind::Confirm { version }, _) => {
                let of = (self.path(at), version);
                confirm_ended(on, of, flown.since, answer.as_ref())
            }
            // A block's request has a chunk.
            (Kind::Block { .. }, None) => Outcome::Failed(Failure::Transport),
        };
        self.slots[at].legs[leg] = None;
        self.settle(at, leg, outcome);
        true
    }

    /// Request `leg` of the fetch in slot `at` ended with `outcome`, and
    /// is no longer in flight.
    fn settle(&mut self, at: usize, leg: usize, outcome: Outcome) {
        let slot = self.slots[at];
        let other = slot.legs[1 - leg].is_some();
        if slot.stage == Stage::Late {
            // Nobody waited for it.
            self.extras -= 1;
            return self.vacate(at);
        }
        // What the other request would say too, or need not say again.
        let decided = matches!(
            outcome,
            Outcome::Filled
                | Outcome::Failed(Failure::Changed)
                | Outcome::Failed(Failure::Origin(404))
        );
        if other && !decided {
            // The other may still bring the block: it is the fetch now.
            self.extras -= 1;
            return;
        }
        let _: bool = self.claims.end(slot.claim, outcome);
        self.counts.ended(outcome);
        self.flying -= 1;
        if leg == 1 && outcome == Outcome::Filled {
            self.counts.raced += 1;
        }
        if slot.young {
            self.unage(at);
        }
        if other {
            self.slots[at].stage = Stage::Late;
        } else {
            self.vacate(at);
        }
    }
}

/// The fetch of block `block` of `version` of `path` into `chunk` ended
/// with `answer`, or with none: the block is entered if the answer is
/// the block.
fn block_ended<IO: Io, P: Placement>(
    on: &mut Parts<'_, IO, P>,
    (path, version, block): (Path<'_>, Version, u32),
    (chunk, asked): (Extent, Asked),
    answer: Option<&Answer>,
) -> Outcome {
    let Some(answer) = answer else {
        return Outcome::Failed(Failure::Transport);
    };
    // The ETag the fetch named, if the path is still at its version.
    let known = on.store.known(path);
    let named = known.filter(|known| known.version() == version);
    let named_etag = named.map(|at| at.etag());
    // The deliberate bug of the start of a fetch, whole: nor is the
    // answer's ETag compared, so that bytes of another version are
    // taken for the block.
    #[cfg(longshore_mutant = "cache_fill_without_if_match")]
    let named_etag = named_etag.filter(|_| false);
    let got = judge::facts(answer, named_etag);
    let current = named.is_some();
    let failure = match judge::block(&got, &asked) {
        Verdict::Block => match on.store.insert(on.x, path, (version, block), chunk) {
            Ok(()) | Err(StoreError::Present) => return Outcome::Filled,
            Err(StoreError::Stale) => Failure::Changed,
            // The store takes no block more: it is stopping, or has no
            // room for one.
            Err(_) => Failure::Unkept,
        },
        Verdict::Changed => {
            forget(on, path, current);
            Failure::Changed
        }
        // Of a version the cache has left: what it knows now may be
        // there, and the request starts over against it.
        Verdict::Gone if !current => Failure::Changed,
        Verdict::Gone => {
            forget(on, path, current);
            Failure::Origin(404)
        }
        Verdict::Refused(status) => Failure::Origin(status),
        Verdict::Wrong => Failure::Body,
    };
    Outcome::Failed(failure)
}

/// The first sight of `path`, sent at `since`, ended with `answer`, or
/// with none: the cache's store learns the object the answer describes,
/// confirmed as of when the question was sent, since the origin may have
/// answered at any moment after.
fn sight_ended<IO: Io, P: Placement>(
    on: &mut Parts<'_, IO, P>,
    path: Path<'_>,
    since: u64,
    answer: Option<&Answer>,
) -> Outcome {
    let Some(answer) = answer else {
        return Outcome::Failed(Failure::Transport);
    };
    let failure = match (judge::sight(&judge::facts(answer, None)), answer.etag()) {
        (Sight::Object(size), Some(etag)) => {
            let object = (etag.as_bytes(), size);
            match on.store.learn(on.x, path, object, since) {
                Ok(version) => {
                    describe(on, path, version);
                    return Outcome::Filled;
                }
                // An object the store does not keep: it has no room, or
                // the object is none it can name.
                Err(_) => Failure::Unkept,
            }
        }
        // An object without an ETag: nothing would tell its next version
        // from this one.
        (Sight::Object(_), None) | (Sight::Wrong, _) => Failure::Body,
        (Sight::Gone, _) => {
            let _: bool = on.store.forget(on.x, path);
            Failure::Origin(404)
        }
        (Sight::Refused(status), _) => Failure::Origin(status),
    };
    Outcome::Failed(failure)
}

/// The answer the origin's store just gave about `path`, which the
/// cache's store knows at `version` from it, describes the object: the
/// store keeps its every describing header line, in the order they came,
/// or knows none of them if they did not come whole or do not fit, and
/// the object's reads are then relayed.
pub(super) fn describe<IO: Io, P: Placement>(
    on: &mut Parts<'_, IO, P>,
    path: Path<'_>,
    version: Version,
) {
    let said = on.s3.get(usize::from(path.origin())).map(S3::said_head);
    match said.filter(SaidHead::complete) {
        Some(said) => {
            let lines = said.headers().filter(|(name, _)| heads::describing(name));
            let _: bool = on.store.describe(path, version, lines);
        }
        None => on.store.undescribe(path, version),
    }
}

/// The origin says the object at `path` is not what the cache knows:
/// the path is forgotten, with every block of it, if `current`: if the
/// cache still knows the path as the fetch that was told so did.
fn forget<IO: Io, P: Placement>(on: &mut Parts<'_, IO, P>, path: Path<'_>, current: bool) {
    if current {
        let _: bool = on.store.forget(on.x, path);
    }
}
