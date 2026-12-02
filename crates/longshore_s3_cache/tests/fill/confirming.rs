// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A question whether a path is still at the version the cache knows:
//! one HEAD however many requests ask it while it waits, or, under a
//! mode that takes its answer, while it is in flight, into no chunk. The
//! same object confirms the version as of when it was asked and keeps
//! its blocks; another is learned, the old blocks dropped and the
//! requests told to start over; none makes the store forget the path.

use super::drive::{parts, Drive, WHOLE};
use super::origin::{body, STEPS};
use super::sighting::{confirmed, object};
use longshore_common::io::Io;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillError, FillSizes, Outcome, Waiter, ANY_SENT};
use longshore_s3_cache::store::{Path, Version};
use std::collections::HashSet;

/// Three blocks, the last one short.
pub const THREE: usize = 2 * WHOLE + 1000;

/// Fills that send the origin one request a fetch.
pub fn drive() -> Drive {
    Drive::new(8, FillSizes::new(8, 128).with_attempts(1))
}

/// Request `tag` asks whether `key` is still at `version`.
pub fn confirm_at(
    d: &mut Drive,
    key: &str,
    version: Version,
    tag: u64,
) -> Result<Waiter, FillError> {
    let path = Path::new(0, key.as_bytes());
    let asked = d.fills.confirm(&mut parts(&mut d.w), path, version, tag);
    d.audit();
    asked
}

/// Request `tag` asks whether `key` is still at the version the store
/// knows.
pub fn confirm(d: &mut Drive, key: &str, tag: u64) -> Result<Waiter, FillError> {
    let version = d.version(key).expect("a path the store knows");
    confirm_at(d, key, version, tag)
}

/// Request `tag` asks whether `key` is still at the version the store
/// knows, under a mode that takes the answer of a question sent at or
/// after `from`.
pub fn confirm_from(d: &mut Drive, key: &str, tag: u64, from: u64) -> Result<Waiter, FillError> {
    let version = d.version(key).expect("a path the store knows");
    let path = Path::new(0, key.as_bytes());
    let asked = d
        .fills
        .confirm_from(&mut parts(&mut d.w), path, version, tag, from);
    d.audit();
    asked
}

/// What the cache holds of the object at `key`.
#[derive(Clone, Debug)]
pub struct Held {
    pub version: Version,
    pub etag: Vec<u8>,
    pub bytes: Vec<u8>,
    pub confirmed: u64,
}

/// The object `bytes` stored at `key`, learned, and its first two
/// blocks cached.
pub fn hold(d: &mut Drive, key: &str, bytes: Vec<u8>) -> Held {
    let etag = d.w.put(key, &bytes);
    let version = d.learn(key);
    assert!(d.want(key, 0, 0).is_ok() && d.want(key, 1, 0).is_ok());
    assert_eq!(d.settle(), [(0, Outcome::Filled); 2]);
    let confirmed = confirmed(d, key);
    Held {
        version,
        etag,
        bytes,
        confirmed,
    }
}

/// The cache holds what `held` says, and nothing confirmed it since.
pub fn kept(d: &mut Drive, key: &str, held: &Held) {
    assert_eq!(d.version(key), Some(held.version));
    let size = held.bytes.len() as u64;
    assert_eq!(object(d, key), Some((held.etag.clone(), size)));
    assert_eq!(confirmed(d, key), held.confirmed, "nothing confirmed it");
    let first = d.cached(held.version, 0, WHOLE);
    assert_eq!(first.as_deref(), Some(&held.bytes[..WHOLE]));
    let second = d.cached(held.version, 1, WHOLE);
    assert_eq!(second.as_deref(), Some(&held.bytes[WHOLE..2 * WHOLE]));
}

/// Turn until no fetch is in flight: the backend's time at the turn the
/// last one was judged in.
pub fn judged_at(d: &mut Drive) -> u64 {
    for _ in 0..STEPS {
        d.w.step();
        let now = d.w.io.now_ns();
        d.collect();
        if d.fills.in_flight() == 0 {
            return now;
        }
    }
    panic!("the question did not end in {STEPS} turns");
}

#[test]
fn the_same_object_is_confirmed_now_and_keeps_its_blocks() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(1, THREE));
    let (free, before) = (d.free_chunks(), d.w.server.requests());
    for _ in 0..3 {
        d.turn();
    }
    let asked = d.w.io.now_ns();
    assert!(held.confirmed < asked);
    assert!(confirm(&mut d, "a", 7).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 1));
    assert_eq!((d.fills.held().count(), d.free_chunks()), (0, free));
    assert_eq!(confirmed(&d, "a"), held.confirmed, "not before the answer");
    let judged = judged_at(&mut d);
    assert_eq!(d.settle(), [(7, Outcome::Filled)]);
    assert!(asked < judged);
    assert_eq!(confirmed(&d, "a"), asked, "as of when it was asked");
    assert_eq!(d.w.server.requests(), before + 1);
    kept(
        &mut d,
        "a",
        &Held {
            confirmed: asked,
            ..held
        },
    );
    assert_eq!(d.w.store.counts().versions(), 1);
    let counts = d.fills.counts();
    assert_eq!(
        (counts.confirms(), counts.sights(), counts.filled()),
        (1, 1, 4)
    );
    assert_eq!(d.free_chunks(), free);
}

#[test]
fn not_modified_confirms_the_version() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(2, THREE));
    let before = d.w.server.requests();
    // With the ETag the cache knows, and with none.
    let head = format!(
        "HTTP/1.1 304 Not Modified\r\nETag: {}\r\n\r\n",
        String::from_utf8_lossy(&held.etag)
    );
    let head: &'static [u8] = Box::leak(head.into_bytes().into_boxed_slice());
    let mut last = held.confirmed;
    for (tag, behavior) in [(1, Behavior::Raw(head)), (2, Behavior::Status(304))] {
        d.turn();
        d.w.server.script(behavior);
        let asked = d.w.io.now_ns();
        assert!(confirm(&mut d, "a", tag).is_ok());
        let judged = judged_at(&mut d);
        assert_eq!(d.settle(), [(tag, Outcome::Filled)]);
        assert!(confirmed(&d, "a") == asked && asked > last && judged > asked);
        last = asked;
        kept(
            &mut d,
            "a",
            &Held {
                confirmed: asked,
                ..held.clone()
            },
        );
    }
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(d.fills.counts().confirms(), 2);
}

#[test]
fn another_object_is_learned_and_the_request_starts_over() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(3, THREE));
    let free = d.free_chunks();
    let is = body(4, WHOLE + 500);
    let etag = d.w.put("a", &is);
    assert_ne!(etag, held.etag);
    // Until it asks, the store knows what it was told.
    kept(&mut d, "a", &held);
    let before = d.w.server.requests();
    // The second under a mode that takes the answer of the first.
    assert!(confirm(&mut d, "a", 1).is_ok() && confirm_from(&mut d, "a", 2, ANY_SENT).is_ok());
    let changed = Outcome::Failed(Failure::Changed);
    assert_eq!(d.settle(), [(1, changed), (2, changed)]);
    assert_eq!(d.w.server.requests(), before + 1);
    // The new object at a new version, its size with it; the old
    // version's blocks are gone.
    let new = d.version("a").expect("the path, known anew");
    assert_ne!(new, held.version);
    assert_eq!(object(&d, "a"), Some((etag, (WHOLE + 500) as u64)));
    assert_eq!(d.cached(held.version, 0, WHOLE), None);
    assert_eq!(d.cached(held.version, 1, WHOLE), None);
    assert_eq!((d.w.store.memory_blocks(), d.free_chunks()), (0, free + 2));
    assert_eq!(
        confirm_at(&mut d, "a", held.version, 3),
        Err(FillError::Stale)
    );
    // Started over, the request finds the new object's bytes.
    assert!(d.want("a", 1, 4).is_ok());
    assert_eq!(d.settle(), [(4, Outcome::Filled)]);
    assert_eq!(d.cached(new, 1, 500).unwrap(), is[WHOLE..]);
    let counts = d.fills.counts();
    assert_eq!((counts.confirms(), counts.changed()), (1, 1));
}

#[test]
fn an_object_gone_from_the_origin_is_forgotten() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(5, THREE));
    let free = d.free_chunks();
    d.w.erase("a");
    assert!(confirm(&mut d, "a", 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Failed(Failure::Origin(404)))]);
    assert_eq!((object(&d, "a"), d.w.store.paths()), (None, 0));
    assert_eq!(d.cached(held.version, 0, WHOLE), None);
    assert_eq!((d.w.store.memory_blocks(), d.free_chunks()), (0, free + 2));
    assert_eq!(
        confirm_at(&mut d, "a", held.version, 2),
        Err(FillError::Stale)
    );
    assert_eq!(d.fills.counts().refused(), 1);
}

#[test]
fn fifty_requests_confirming_one_path_are_one_head() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(6, THREE));
    let other = hold(&mut d, "b", body(7, THREE));
    let before = d.w.server.requests();
    let mut places: HashSet<Waiter> = HashSet::new();
    // Under a mode that takes the answer of a question already sent.
    let ask = |drive: &mut Drive, tag| confirm_from(drive, "a", tag, ANY_SENT);
    for tag in 0..30 {
        assert!(places.insert(ask(&mut d, tag).expect("a place to wait")));
    }
    // One that comes while the question is on its way waits for it too.
    d.turn();
    assert_eq!((d.fills.in_flight(), d.answers.len()), (1, 0));
    for tag in 30..50 {
        assert!(places.insert(ask(&mut d, tag).expect("a place to wait")));
    }
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 50));
    // Another path is another question; a first sight of the path is
    // another question too, which it does not join.
    assert!(confirm(&mut d, "b", 50).is_ok());
    assert!(d.sight("a", 51).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (3, 52));
    assert_eq!(d.fills.held().count(), 0);
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    let all: Vec<(u64, Outcome)> = (0..52).map(|tag| (tag, Outcome::Filled)).collect();
    assert_eq!(answers, all);
    assert_eq!(d.w.server.requests(), before + 3);
    assert_eq!(d.fills.counts().confirms(), 2);
    assert!(confirmed(&d, "a") > held.confirmed && confirmed(&d, "b") > other.confirmed);
    assert_eq!(d.version("a"), Some(held.version));
}

#[test]
fn a_question_waits_its_turn_and_counts_in_the_bound() {
    let mut d = Drive::new(8, FillSizes::new(1, 64).with_room(2).with_attempts(1));
    let held = hold(&mut d, "a", body(8, THREE));
    let _: Held = hold(&mut d, "b", body(9, THREE));
    let waited = d.fills.counts().waited();
    // A block of `a` in flight, and questions behind it: of `b`, and of
    // `a`, which one more joins; past the room, one is refused.
    assert!(d.want("a", 2, 1).is_ok());
    assert!(confirm(&mut d, "b", 2).is_ok() && confirm(&mut d, "a", 3).is_ok());
    assert!(confirm(&mut d, "a", 4).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.queued()), (1, 2));
    let refused = d.sight("c", 5);
    assert_eq!(refused, Err(FillError::Fills));
    let answers = d.settle();
    let order: Vec<u64> = answers.iter().map(|(tag, _)| *tag).collect();
    assert_eq!(order, [1, 2, 3, 4], "in turn");
    assert!(answers
        .iter()
        .all(|(_, outcome)| *outcome == Outcome::Filled));
    assert_eq!(d.fills.counts().waited(), waited + 2);
    assert!(confirmed(&d, "a") > held.confirmed);
    // Never raced: a question takes no chunk and is asked once.
    assert_eq!((d.fills.counts().races(), d.fills.held().count()), (0, 0));
}
