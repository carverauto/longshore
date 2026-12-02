// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A first sight in flight when a write of its path is answered is
//! spoiled: the origin may have answered it with the object before the
//! write, which the cache must not learn again. Its requests start over,
//! a request that comes after asks anew, and nothing else in flight is
//! touched.

use super::drive::{Drive, WHOLE};
use super::origin::body;
use longshore_s3_cache::fill::{Failure, FillSizes, Outcome, Waiter};
use longshore_s3_cache::store::{Path, Version};

/// The path every test here asks about.
const A: Path<'static> = Path::new(0, b"a");

/// Fills of one fetch at a time, with room for four to wait.
fn drive() -> Drive {
    Drive::new(8, FillSizes::new(1, 64).with_room(4).with_attempts(1))
}

/// Step the backend until the origin has taken one more request, its
/// answer not yet handed to the fills.
fn answered_at_origin(d: &mut Drive) {
    let before = d.w.server.requests();
    while d.w.server.requests() == before {
        d.w.step();
    }
}

#[test]
fn a_sight_answered_before_a_write_teaches_nothing() {
    let (mut d, old, new) = (drive(), body(1, 300), body(2, 300));
    let _: Vec<u8> = d.w.put("a", &old);
    let _: Waiter = d.sight("a", 1).expect("asked");
    answered_at_origin(&mut d);
    let etag =
        d.w.server
            .store_object("/a", &new)
            .expect("stored")
            .to_vec();
    assert_eq!(d.fills.spoil(A), 1);
    d.audit();
    assert_eq!(d.settle(), [(1, Outcome::Failed(Failure::Changed))]);
    assert!(d.w.store.known(A).is_none(), "the old object not learned");
    assert_eq!(d.fills.counts().spoiled(), 1);
    // Asked again, the origin says what is there now.
    let _: Waiter = d.sight("a", 2).expect("asked");
    assert_eq!(d.settle(), [(2, Outcome::Filled)]);
    assert_eq!(d.w.store.known(A).map(|k| k.etag().to_vec()), Some(etag));
}

#[test]
fn unspoiled_the_same_sight_would_teach_the_object_before_the_write() {
    let (mut d, old, new) = (drive(), body(1, 300), body(2, 300));
    let etag = d.w.put("a", &old);
    let _: Waiter = d.sight("a", 1).expect("asked");
    answered_at_origin(&mut d);
    let _: &[u8] = d.w.server.store_object("/a", &new).expect("stored");
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    assert_eq!(d.w.store.known(A).map(|k| k.etag().to_vec()), Some(etag));
}

#[test]
fn a_request_after_the_write_asks_anew_beside_the_spoiled_sight() {
    let mut d = Drive::new(8, FillSizes::new(2, 64).with_attempts(1));
    let _: Vec<u8> = d.w.put("a", &body(1, 300));
    let _: Waiter = d.sight("a", 1).expect("asked");
    assert_eq!(d.fills.spoil(A), 1);
    let _: Waiter = d.sight("a", 2).expect("asked");
    assert_eq!(d.fills.in_flight(), 2, "not joined to the spoiled one");
    let answers = d.settle();
    assert!(answers.contains(&(1, Outcome::Failed(Failure::Changed))));
    assert!(answers.contains(&(2, Outcome::Filled)));
    assert!(d.w.store.known(A).is_some());
}

#[test]
fn only_a_sight_in_flight_is_spoiled() {
    let mut d = drive();
    let bytes = body(1, 2 * WHOLE);
    let _: Vec<u8> = d.w.put("a", &bytes);
    let _: Vec<u8> = d.w.put("b", &bytes);
    let _: Vec<u8> = d.w.put("c", &bytes);
    let _: Version = d.learn("b");
    // A block of `b` in flight, then sights of `c` and `a` waiting.
    let _: Waiter = d.want("b", 0, 1).expect("fetched");
    let _: Waiter = d.sight("c", 2).expect("waits");
    let _: Waiter = d.sight("a", 3).expect("waits");
    assert_eq!(d.fills.queued(), 2);
    let b = Path::new(0, b"b");
    assert_eq!((d.fills.spoil(b), d.fills.spoil(A)), (0, 0));
    let answers = d.settle();
    assert_eq!(
        answers,
        [
            (1, Outcome::Filled),
            (2, Outcome::Filled),
            (3, Outcome::Filled)
        ]
    );
    assert_eq!(d.fills.counts().spoiled(), 0);
}
