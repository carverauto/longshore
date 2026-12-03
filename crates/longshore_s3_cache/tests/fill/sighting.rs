// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The first sight of a path: one question to the origin however many
//! requests ask it, into no chunk, and the store knows the object the
//! answer names: anew when it changed, confirmed when it did not.

use super::drive::{parts, Drive, WHOLE};
use super::origin::{body, STEPS};
use super::origins;
use longshore_common::io::Io;
use longshore_s3_cache::fill::{FillError, FillSizes, Outcome, Waiter};
use longshore_s3_cache::store::Path;
use std::collections::HashSet;

/// Three blocks, the last one short.
const THREE: usize = 2 * WHOLE + 1000;

pub fn drive() -> Drive {
    Drive::new(8, FillSizes::new(8, 128))
}

/// What the store knows of the object at `key`: its ETag and its size.
pub fn object(d: &Drive, key: &str) -> Option<(Vec<u8>, u64)> {
    let known = d.w.store.known(Path::new(0, key.as_bytes()))?;
    Some((known.etag().to_vec(), known.size()))
}

/// When the origin last said what the object at `key` is.
pub fn confirmed(d: &Drive, key: &str) -> u64 {
    let known = d.w.store.known(Path::new(0, key.as_bytes()));
    known.expect("a path the store knows").confirmed_ns()
}

/// Turn until no fetch is in flight: the backend's time at the turn the
/// last one was judged in.
fn judged_at(d: &mut Drive) -> u64 {
    for _ in 0..STEPS {
        d.w.step();
        let now = d.w.io.now_ns();
        d.collect();
        if d.fills.in_flight() == 0 {
            return now;
        }
    }
    panic!("the fetch did not end in {STEPS} turns");
}

#[test]
fn a_path_is_learned_before_any_block() {
    let (mut d, bytes) = (drive(), body(1, THREE));
    let etag = d.w.put("a", &bytes);
    // A path the store does not know has no block to want, at any
    // version: nothing is sent, and nobody waits.
    let any = crate::versions(1)[0];
    let (free, before) = (d.free_chunks(), d.w.server.requests());
    assert_eq!(d.want_at("a", (any, 0), 9), Err(FillError::Stale));
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (0, 0));
    assert!(d.sight("a", 7).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 1));
    // The question lands in no chunk, and the store knows nothing of
    // the path while it is in flight.
    let mut turns = 0;
    while d.fills.in_flight() == 1 {
        assert_eq!((d.fills.held().count(), d.free_chunks()), (0, free));
        assert_eq!(object(&d, "a"), None);
        assert!(!d.fills.at_rest() && turns < STEPS);
        d.turn();
        turns += 1;
    }
    assert!(turns > 1, "the answer took turns to come");
    assert_eq!(d.settle(), [(7, Outcome::Filled)]);
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!(object(&d, "a"), Some((etag, THREE as u64)));
    assert_eq!((d.fills.held().count(), d.free_chunks()), (0, free));
    let counts = d.fills.counts();
    assert_eq!(
        (counts.sights(), counts.blocks(), counts.filled()),
        (1, 0, 1)
    );
    // Now its blocks are there to want.
    let version = d.version("a").expect("the path that was learned");
    assert!(d.want("a", 2, 8).is_ok());
    assert_eq!(d.settle(), [(8, Outcome::Filled)]);
    assert_eq!(d.cached(version, 2, 1000).unwrap(), bytes[2 * WHOLE..]);
}

#[test]
fn fifty_requests_for_an_unknown_path_are_one_question() {
    let mut d = drive();
    let etag = d.w.put("a", &body(2, 900));
    let before = d.w.server.requests();
    let mut places: HashSet<Waiter> = HashSet::new();
    for tag in 0..30 {
        assert!(places.insert(d.sight("a", tag).expect("a place to wait")));
    }
    // One that comes while the question is on its way waits for it too.
    d.turn();
    assert_eq!((d.fills.in_flight(), d.answers.len()), (1, 0));
    for tag in 30..50 {
        assert!(places.insert(d.sight("a", tag).expect("a place to wait")));
    }
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 50));
    assert_eq!(d.fills.held().count(), 0);
    assert_eq!(places.len(), 50, "each waits at a place of its own");
    let all: Vec<(u64, Outcome)> = (0..50).map(|tag| (tag, Outcome::Filled)).collect();
    assert_eq!(d.settle(), all);
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!(object(&d, "a"), Some((etag, 900)));
    let counts = d.fills.counts();
    assert_eq!((counts.sights(), counts.filled()), (1, 1));
    assert_eq!((d.fills.waiting(), d.w.store.paths()), (0, 1));
}

#[test]
fn two_paths_are_two_questions_and_the_origin_is_part_of_a_path() {
    // Two origins, each with a store of its own that asks the rig's
    // one server.
    let mut d = origins::drive(2, 8, FillSizes::new(8, 128));
    let a = d.w.put("a", &body(3, 700));
    let b = d.w.put("b", &body(4, 800));
    let before = d.w.server.requests();
    assert_eq!(d.w.origins[1].connects(), 0);
    assert!(d.sight("a", 1).is_ok() && d.sight("b", 2).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 2));
    assert_eq!(origins::busy(&d), [2, 0]);
    // The same key under the other origin is another path, with a
    // question of its own, through that origin's store: not one more
    // that waits for the first.
    let elsewhere = Path::new(1, b"a");
    let seen = d.fills.sight(&mut parts(&mut d.w), elsewhere, 3);
    d.audit();
    assert!(seen.is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (3, 3));
    assert_eq!(origins::busy(&d), [2, 1]);
    // And one more for the first path waits for the first question.
    assert!(d.sight("a", 4).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (3, 4));
    assert_eq!(origins::busy(&d), [2, 1]);
    let mut answers = d.settle();
    let place = |tag: u64| answers.iter().position(|(of, _)| *of == tag).unwrap();
    assert_eq!(place(4), place(1) + 1, "answered with its question");
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(answers, [1, 2, 3, 4].map(|tag| (tag, Outcome::Filled)));
    assert_eq!(d.w.server.requests(), before + 3);
    assert_eq!(d.fills.counts().sights(), 3);
    assert_eq!(d.w.origins[1].connects(), 1, "the other origin's store");
    assert_eq!(object(&d, "a"), Some((a.clone(), 700)));
    assert_eq!(object(&d, "b"), Some((b, 800)));
    // Each path is an object of its own to the store.
    let other = d.w.store.known(elsewhere).expect("the other origin's");
    assert_eq!((other.etag(), other.size()), (&a[..], 700));
    let versions = [d.version("a"), d.version("b"), Some(other.version())];
    assert!(versions[0] != versions[1] && versions[0] != versions[2]);
    assert!(versions[1] != versions[2] && d.w.store.paths() == 3);
}

#[test]
fn an_object_that_changed_is_learned_at_a_new_version() {
    let (mut d, was) = (drive(), body(5, THREE));
    let first = d.w.put("a", &was);
    let old = d.learn("a");
    assert!(d.want("a", 0, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    assert_eq!(d.cached(old, 0, WHOLE).unwrap(), was[..WHOLE]);
    let is = body(6, WHOLE + 500);
    let second = d.w.put("a", &is);
    assert_ne!(first, second);
    // Until it looks again, the store knows what it was told.
    assert_eq!(object(&d, "a"), Some((first, THREE as u64)));
    let (free, before) = (d.free_chunks(), d.w.server.requests());
    assert!(d.sight("a", 2).is_ok());
    assert_eq!(d.settle(), [(2, Outcome::Filled)]);
    assert_eq!(d.w.server.requests(), before + 1);
    let new = d.version("a").expect("the path, known anew");
    assert_ne!(new, old);
    assert_eq!(object(&d, "a"), Some((second, (WHOLE + 500) as u64)));
    // What was cached of the old version went with it.
    assert_eq!(d.cached(old, 0, WHOLE), None);
    assert_eq!((d.w.store.memory_blocks(), d.free_chunks()), (0, free + 1));
    assert_eq!(d.w.store.counts().versions(), 2);
    assert_eq!(d.want_at("a", (old, 0), 3), Err(FillError::Stale));
    // A block of the new version is the new object's bytes.
    assert!(d.want("a", 0, 4).is_ok() && d.want("a", 1, 5).is_ok());
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(answers, [(4, Outcome::Filled), (5, Outcome::Filled)]);
    assert_eq!(d.cached(new, 0, WHOLE).unwrap(), is[..WHOLE]);
    assert_eq!(d.cached(new, 1, 500).unwrap(), is[WHOLE..]);
    assert_eq!(d.want("a", 2, 6), Err(FillError::NoSuchBlock));
}

#[test]
fn a_path_seen_again_unchanged_is_confirmed_and_keeps_its_blocks() {
    let (mut d, bytes) = (drive(), body(7, THREE));
    let etag = d.w.put("a", &bytes);
    let sent = d.w.io.now_ns();
    assert!(d.sight("a", 1).is_ok());
    let learned = judged_at(&mut d);
    assert_eq!(confirmed(&d, "a"), sent, "as of when it was asked");
    let version = d.version("a").expect("the path that was learned");
    assert!(d.want("a", 1, 2).is_ok());
    assert_eq!(
        d.settle(),
        [(1, Outcome::Filled), (2, Outcome::Filled)],
        "the sight, then the block"
    );
    assert_eq!(confirmed(&d, "a"), sent, "a block confirms nothing");
    let (asked, before) = (d.w.io.now_ns(), d.w.server.requests());
    assert!(learned < asked);
    assert!(d.sight("a", 3).is_ok());
    assert_eq!(confirmed(&d, "a"), sent, "not before the answer");
    // Confirmed at the backend's time when the question was sent: the
    // origin may have answered at any moment after.
    let judged = judged_at(&mut d);
    assert!(asked < judged && judged <= d.w.io.now_ns());
    assert_eq!(confirmed(&d, "a"), asked);
    assert_eq!(d.settle(), [(3, Outcome::Filled)]);
    assert_eq!(d.w.server.requests(), before + 1);
    // The same object: its version, and what is cached of it, stay.
    assert_eq!(d.version("a"), Some(version));
    assert_eq!(object(&d, "a"), Some((etag, THREE as u64)));
    assert_eq!(
        d.cached(version, 1, WHOLE).unwrap(),
        bytes[WHOLE..2 * WHOLE]
    );
    assert_eq!(d.w.store.memory_blocks(), 1);
    assert_eq!(d.w.store.counts().versions(), 1);
    let counts = d.fills.counts();
    assert_eq!(
        (counts.sights(), counts.blocks(), counts.filled()),
        (2, 1, 3)
    );
}

#[test]
fn an_empty_object_is_learned_and_has_no_block() {
    let mut d = drive();
    let etag = d.w.put("e", &[]);
    assert!(d.sight("e", 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    assert_eq!(object(&d, "e"), Some((etag, 0)));
    let before = d.w.server.requests();
    assert_eq!(d.want("e", 0, 2), Err(FillError::NoSuchBlock));
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (0, 0));
    assert_eq!(d.w.server.requests(), before);
    assert_eq!(d.fills.counts().blocks(), 0);
}

#[test]
fn a_request_that_leaves_a_sight_is_not_answered() {
    let mut d = drive();
    let etag = d.w.put("a", &body(8, 300));
    let before = d.w.server.requests();
    let first = d.sight("a", 1).expect("a place to wait");
    let second = d.sight("a", 2).expect("a place to wait");
    let third = d.sight("a", 3).expect("a place to wait");
    assert!(d.fills.leave(second));
    d.audit();
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 2));
    assert!(!d.fills.leave(second), "it left once");
    // The one that asked leaves too, while the question is on its way:
    // the question goes on, for the one that stayed.
    d.turn();
    assert!(d.fills.leave(first));
    d.audit();
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 1));
    assert_eq!(d.settle(), [(3, Outcome::Filled)]);
    assert!(!d.fills.leave(third), "it was answered");
    assert!(!d.fills.leave(first) && !d.fills.leave(second));
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!(object(&d, "a"), Some((etag, 300)));
}

#[test]
fn a_sight_nobody_waits_for_still_teaches_the_store() {
    let mut d = drive();
    let etag = d.w.put("a", &body(9, 300));
    let only = d.sight("a", 1).expect("a place to wait");
    assert!(d.fills.leave(only));
    d.audit();
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 0));
    assert!(!d.fills.at_rest(), "the question is on its way");
    // One that comes now waits for it, and leaves as well.
    let late = d.sight("a", 2).expect("a place to wait");
    assert_eq!(d.fills.counts().sights(), 1);
    assert!(d.fills.leave(late));
    assert_eq!(d.settle(), []);
    assert_eq!(object(&d, "a"), Some((etag, 300)));
    assert_eq!(d.fills.counts().filled(), 1);
    assert!(!d.fills.leave(only) && !d.fills.leave(late));
}
