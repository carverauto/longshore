// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A question whether a path is still at the version the cache knows:
//! what a hit asks first under `validate`, past its period under `ttl`,
//! and for a path kept from an earlier run under `through`.
//!
//! It is a HEAD, asked once for the requests that need it of one version
//! of one path, like a first sight: it waits its turn, counts in the
//! bound, and is not raced. A request waits for one that waits its turn,
//! since that is sent after the request came; for one already sent only
//! if its mode takes an answer to a question sent then
//! ([`crate::modes::sent_from`]): under `validate` never, under `ttl`
//! while the period from its sending runs. Else it asks its own, beside
//! the one in flight.
//!
//! It is also how the cache learns what describes an object it knows
//! without: a version learned from a write, a listing or a log is
//! confirmed before its first hit, in every mode, and the answer's
//! describing lines are kept with it (`Store::describe`); an answer at
//! the same ETag with other lines replaces them. A "not modified"
//! describes nothing, and leaves them as they are.
//!
//! What the origin answers decides, of the path as the cache knows it
//! when the answer comes:
//!
//! - not modified, or the object at the ETag and size the cache knows:
//!   the version is confirmed, as of when the question was sent, and
//!   keeps its blocks: `Filled`, or `Failed(Changed)` if it is another
//!   version than the question was of;
//! - another object: the cache learns it, at a new version, and drops
//!   what it held of the old: `Failed(Changed)`, and the request starts
//!   over against the new;
//! - no object: the path is forgotten: `Failed(Origin(404))`;
//! - anything else, or no answer: the path is kept as it is, and the
//!   request fails, since what is cached is not served unconfirmed. (An
//!   object the store cannot keep is told `Failed(Unkept)`; if it is
//!   another than the version known, the path is forgotten.)
//!
//! A path that left the version while the question waited or was asked
//! is judged as it is known now; but another object, or none, may be
//! older than what the cache learned meanwhile, so it is not learned:
//! the path is forgotten, and the request, told `Failed(Changed)`,
//! looks again. A path forgotten meanwhile is told `Failed(Changed)`.
//! So a request told `Changed` finds the path unknown, or known as its
//! own question found it.

use super::claims::{Failure, Outcome, Waiter};
use super::ended::describe;
use super::fills::{Fills, Kind, NONE_SENT};
use super::judge::{self, Confirm};
use super::parts::{FillError, Parts};
use crate::store::{Path, Placement, Version, ETAG_MOST};
use longshore_common::io::Io;
use longshore_s3::report::Answer;

impl Fills {
    /// The request `tag` needs to know whether `path`, which the cache
    /// knows at `version`, is still that object at the origin: it waits
    /// for the question about that version of the path that waits its
    /// turn, and is answered through [`Fills::next_answer`]. If none
    /// waits, one is asked, or waits its turn. Refused with
    /// [`FillError::Stale`] if the path is not at `version`.
    /// [`Fills::confirm_from`] with [`NONE_SENT`].
    pub fn confirm<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        path: Path<'_>,
        version: Version,
        tag: u64,
    ) -> Result<Waiter, FillError> {
        self.confirm_from(on, path, version, tag, NONE_SENT)
    }

    /// As [`Fills::confirm`], waiting also for a question in flight that
    /// was sent at or after `sent_from` on the backend's clock.
    pub fn confirm_from<IO: Io, P: Placement>(
        &mut self,
        on: &mut Parts<'_, IO, P>,
        path: Path<'_>,
        version: Version,
        tag: u64,
        sent_from: u64,
    ) -> Result<Waiter, FillError> {
        let _: &str = self.key_of(path)?;
        let at = |known: &crate::store::Known<'_>| known.version() == version;
        if on.store.known(path).filter(at).is_none() {
            return Err(FillError::Stale);
        }
        self.ask(on, path, Kind::Confirm { version }, (tag, sent_from))
    }
}

/// The question whether `path` is still at `version`, sent at `since`,
/// ended with `answer`, or with none.
pub(super) fn confirm_ended<IO: Io, P: Placement>(
    on: &mut Parts<'_, IO, P>,
    (path, version): (Path<'_>, Version),
    since: u64,
    answer: Option<&Answer>,
) -> Outcome {
    let Some(answer) = answer else {
        return Outcome::Failed(Failure::Transport);
    };
    let Some(known) = on.store.known(path) else {
        return Outcome::Failed(Failure::Changed);
    };
    // What the store knows, kept apart from it while it learns.
    let (mut etag, len, size) = ([0; ETAG_MOST], known.etag().len(), known.size());
    etag[..len].copy_from_slice(known.etag());
    let asked = Question {
        path,
        version,
        at: known.version(),
        since,
    };
    let failure = match judge::confirm(&judge::facts(answer, Some(&etag[..len]))) {
        // A "not modified" says only part of what describes the object.
        Confirm::Unchanged => return learn(on, asked, (&etag[..len], size), false),
        Confirm::Object(bytes) => match answer.etag() {
            Some(theirs) => return learn(on, asked, (theirs.as_bytes(), bytes), true),
            // An object without an ETag: nothing tells it from the
            // version known.
            None => Failure::Body,
        },
        Confirm::Gone => {
            let _: bool = on.store.forget(on.x, path);
            // Of a version the cache has left, it may be older than
            // what the cache learned since: the request looks again.
            if asked.at == version {
                Failure::Origin(404)
            } else {
                Failure::Changed
            }
        }
        Confirm::Refused(status) => Failure::Origin(status),
        Confirm::Wrong => Failure::Body,
    };
    Outcome::Failed(failure)
}

/// A question about `path` of `version`, sent at `since`, the path at
/// version `at` when it was answered.
#[derive(Clone, Copy)]
struct Question<'p> {
    path: Path<'p>,
    version: Version,
    at: Version,
    since: u64,
}

/// The origin says the path `asked` was of is `object` now: the store
/// learns it, confirmed as of when the question was sent, and, if
/// `described`, what the answer says describes it, which may have
/// changed at the same ETag. The same as `version` is confirmed; another
/// is the object changed. Of a path that left the version meanwhile,
/// only the object known now is learned.
fn learn<IO: Io, P: Placement>(
    on: &mut Parts<'_, IO, P>,
    asked: Question<'_>,
    object: (&[u8], u64),
    described: bool,
) -> Outcome {
    let Question {
        path,
        version,
        at,
        since,
    } = asked;
    let known = |parts: &Parts<'_, IO, P>| {
        parts
            .store
            .known(path)
            .is_some_and(|known| known.version() == at && (known.etag(), known.size()) == object)
    };
    if at != version && !known(on) {
        let _: bool = on.store.forget(on.x, path);
        return Outcome::Failed(Failure::Changed);
    }
    let learned = on.store.learn(on.x, path, object, since);
    if let (Ok(learned), true) = (learned, described) {
        describe(on, path, learned);
    }
    match learned {
        Ok(learned) if learned == version => Outcome::Filled,
        Ok(_) => Outcome::Failed(Failure::Changed),
        // An object the store does not keep: it is not ready, or the
        // object is none it can name. A version the origin no longer has
        // is not kept either.
        Err(_) => {
            if !known(on) {
                let _: bool = on.store.forget(on.x, path);
            }
            Outcome::Failed(Failure::Unkept)
        }
    }
}
