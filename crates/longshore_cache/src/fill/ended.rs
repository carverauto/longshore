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
//! found under another.

use super::claims::{Failure, Outcome};
use super::fills::{Fetch, Fills, Parts};
use super::judge::{self, Asked, Sight, Verdict};
use crate::store::{Path, Placement, StoreError, Version};
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_s3::report::Answer;
use longshore_s3::s3::Done;

impl Fills {
    /// An operation of the origin's store ended. `false` if it was not
    /// a fetch of these fills. Else the fetch is judged: its block is
    /// in the cache's store or its path known there, or not, and every
    /// request that waited for it has an answer to be taken.
    pub fn on_done<IO: Io, P: Placement>(&mut self, on: &mut Parts<'_, IO, P>, done: Done) -> bool {
        let at = done.token().wrapping_sub(self.sizes.token_base);
        let Some(at) = usize::try_from(at).ok().filter(|at| *at < self.slots.len()) else {
            return false;
        };
        let slot = self.slots[at];
        let answer = judge::answered(&done.outcome());
        let (claim, outcome) = match slot.fetch {
            Fetch::Free => return false,
            Fetch::Block {
                claim,
                version,
                block,
                chunk,
                asked,
            } => {
                let of = (self.path(at), version, block);
                let outcome = block_ended(on, of, (chunk, asked), answer.as_ref());
                let _: bool = on.store.release(on.x, chunk);
                (claim, outcome)
            }
            Fetch::Sight { claim } => (claim, sight_ended(on, self.path(at), answer.as_ref())),
        };
        let _: bool = self.claims.end(claim, outcome);
        self.counts.ended(outcome);
        let freed = &mut self.slots[at];
        (freed.fetch, freed.key_len, freed.next) = (Fetch::Free, 0, self.free);
        self.free = at as u32;
        self.flying -= 1;
        true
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
    let got = judge::facts(answer, named.map(|at| at.etag()));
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
        Verdict::Gone => {
            forget(on, path, current);
            Failure::Origin(404)
        }
        Verdict::Refused(status) => Failure::Origin(status),
        Verdict::Wrong => Failure::Body,
    };
    Outcome::Failed(failure)
}

/// The first sight of `path` ended with `answer`, or with none: the
/// cache's store learns the object the answer describes.
fn sight_ended<IO: Io, P: Placement>(
    on: &mut Parts<'_, IO, P>,
    path: Path<'_>,
    answer: Option<&Answer>,
) -> Outcome {
    let Some(answer) = answer else {
        return Outcome::Failed(Failure::Transport);
    };
    let failure = match (judge::sight(&judge::facts(answer, None)), answer.etag()) {
        (Sight::Object(size), Some(etag)) => {
            let object = (etag.as_bytes(), size);
            match on.store.learn(on.x, path, object, on.io.now_ns()) {
                Ok(_) => return Outcome::Filled,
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

/// The origin says the object at `path` is not what the cache knows:
/// the path is forgotten, with every block of it, if `current`: if the
/// cache still knows the path as the fetch that was told so did.
fn forget<IO: Io, P: Placement>(on: &mut Parts<'_, IO, P>, path: Path<'_>, current: bool) {
    if current {
        let _: bool = on.store.forget(on.x, path);
    }
}
