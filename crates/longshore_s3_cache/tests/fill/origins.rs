// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Several origins: a path of origin `n` is fetched through the `n`th
//! store the fills are given and through no other, the same key under
//! two origins is two paths, and a path of an origin with no store is
//! refused. The rig's stores all ask one server, so which one asked is
//! read from the stores themselves.

use super::drive::{parts, Drive, WHOLE};
use super::origin::{body, World, BLOCK, PATHS, STEPS};
use super::refusing::{end, refused, refused_at_rest, GONE};
use longshore_common::sim::Faults;
use longshore_s3::s3::Done;
use longshore_s3_cache::fill::{Failure, FillError, FillSizes, Outcome, Waiter};
use longshore_s3_cache::store::{Path, StoreSizes, Version};

const FILLED: Outcome = Outcome::Filled;
/// Two blocks.
const TWO: usize = 2 * WHOLE;

/// Fills of `sizes` beside a store of `chunks` memory chunks, in a
/// world of `origins` origins.
pub fn drive(origins: u32, chunks: u32, sizes: FillSizes) -> Drive {
    let store = StoreSizes::new(chunks, PATHS).with_block(BLOCK);
    let w = World::with_origins(1, Faults::default(), store, origins);
    Drive::on(w, sizes)
}

/// The key `a` under `origin`.
const fn at(origin: u16) -> Path<'static> {
    Path::new(origin, b"a")
}

/// The version the store knows the object at `path` as.
fn version(d: &Drive, path: Path<'_>) -> Option<Version> {
    d.w.store.known(path).map(|known| known.version())
}

/// Request `tag` needs to know which object is at `path`.
fn sight(d: &mut Drive, path: Path<'_>, tag: u64) -> Result<Waiter, FillError> {
    let seen = d.fills.sight(&mut parts(&mut d.w), path, tag);
    d.audit();
    seen
}

/// Request `tag` needs block `block` of `version` of the object at
/// `path`.
fn want_at(
    d: &mut Drive,
    path: Path<'_>,
    of: (Version, u32),
    tag: u64,
) -> Result<Waiter, FillError> {
    let wanted = d.fills.want(&mut parts(&mut d.w), path, of, tag);
    d.audit();
    wanted
}

/// Request `tag` needs block `block` of the object at `path`, as the
/// store knows it.
fn want(d: &mut Drive, path: Path<'_>, block: u32, tag: u64) -> Result<Waiter, FillError> {
    let known = version(d, path).expect("a path the store knows");
    want_at(d, path, (known, block), tag)
}

/// Learn which object is at `path`: its version.
fn learn(d: &mut Drive, path: Path<'_>) -> Version {
    assert!(sight(d, path, u64::MAX).is_ok());
    assert_eq!(d.settle(), [(u64::MAX, FILLED)]);
    version(d, path).expect("a path that was learned")
}

/// Operations each origin's store has not yet given back.
pub fn busy(d: &Drive) -> [usize; 2] {
    [d.w.origins[0].in_progress(), d.w.origins[1].in_progress()]
}

/// Connections each origin's store has opened.
fn connects(d: &Drive) -> [u64; 2] {
    [d.w.origins[0].connects(), d.w.origins[1].connects()]
}

#[test]
fn a_path_of_an_origin_the_fills_have_no_store_of_is_refused() {
    let mut d = Drive::new(4, FillSizes::new(4, 8));
    let _: Vec<u8> = d.w.put("a", &body(1, TWO));
    let here = d.learn("a");
    // The cache's store keeps a path of any origin. The fills fetch
    // through the stores they are given: here one, the first origin's.
    let object: (&[u8], u64) = (b"\"etag\"", TWO as u64);
    let there = d.w.store.learn(&mut d.w.x, at(1), object, 0).unwrap();
    refused_at_rest(&mut d, |d| {
        // Known to the store or not, at its own version or another's.
        for origin in [1, 2, u16::MAX] {
            let path = Path::new(origin, b"a");
            assert_eq!(sight(d, path, 1), Err(FillError::Origin), "{origin}");
            for known in [there, here] {
                let wanted = want_at(d, path, (known, 0), 2);
                assert_eq!(wanted, Err(FillError::Origin), "origin {origin}");
            }
        }
    });
    assert_eq!((d.w.origins.len(), d.w.origins[0].in_progress()), (1, 0));
    // The first origin's is fetched as ever, and nothing is forgotten.
    assert!(d.want("a", 1, 3).is_ok());
    assert_eq!(d.settle(), [(3, FILLED)]);
    assert_eq!(version(&d, at(1)), Some(there));

    // With two stores the second origin's is taken, and the third's not.
    let mut two = drive(2, 4, FillSizes::new(4, 8));
    refused_at_rest(&mut two, |two| {
        assert_eq!(sight(two, Path::new(2, b"a"), 1), Err(FillError::Origin));
    });
    assert!(sight(&mut two, at(1), 2).is_ok());
    assert_eq!(two.settle(), [(2, GONE)]);
    assert_eq!((connects(&two), two.w.server.requests()), ([0, 1], 1));
}

#[test]
fn an_origin_with_no_store_is_said_before_what_the_fills_have_no_room_for() {
    let mut d = Drive::new(4, FillSizes::new(1, 1));
    let _: Vec<u8> = d.w.put("a", &body(1, TWO));
    let here = d.learn("a");
    assert!(d.want("a", 0, 1).is_ok());
    refused(&mut d, |d| {
        // As many requests wait as the fills are planned for: one more
        // of the first origin is told so.
        assert_eq!(d.sight("b", 2), Err(FillError::Waiters));
        assert_eq!(d.want("a", 1, 2), Err(FillError::Waiters));
        // One of an origin with no store is told that, whatever waits.
        assert_eq!(sight(d, at(1), 2), Err(FillError::Origin));
        let wanted = want_at(d, at(1), (here, 1), 2);
        assert_eq!(wanted, Err(FillError::Origin));
    });
    assert_eq!(d.settle(), [(1, FILLED)]);
}

#[test]
fn a_block_of_the_second_origin_is_fetched_through_its_store_alone() {
    let (mut d, bytes) = (drive(2, 4, FillSizes::new(4, 8)), body(2, TWO));
    let etag = d.w.put("a", &bytes);
    // The rig stored it through the first store, on one connection.
    let (before, opened) = (d.w.server.requests(), connects(&d));
    assert_eq!(opened, [1, 0]);
    assert!(sight(&mut d, at(1), 1).is_ok());
    assert_eq!((d.fills.in_flight(), busy(&d)), (1, [0, 1]));
    assert_eq!(d.settle(), [(1, FILLED)]);
    // The path learned is the second origin's, and no other.
    let known = d.w.store.known(at(1)).expect("the path asked about");
    assert_eq!((known.etag(), known.size()), (&etag[..], TWO as u64));
    let there = known.version();
    assert_eq!((version(&d, at(0)), d.w.store.paths()), (None, 1));
    assert!(want(&mut d, at(1), 1, 2).is_ok());
    assert_eq!((d.fills.in_flight(), busy(&d)), (1, [0, 1]));
    // The first origin's store is asked for nothing while it is fetched.
    while !d.fills.at_rest() {
        d.turn();
        assert_eq!(busy(&d)[0], 0);
    }
    assert_eq!(core::mem::take(&mut d.answers), [(2, FILLED)]);
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(connects(&d), [1, 1], "the second store's own connection");
    // The block is entered under the second origin's path.
    assert_eq!(d.cached(there, 1, WHOLE).unwrap(), bytes[WHOLE..]);
    assert_eq!((d.w.store.memory_blocks(), d.w.store.paths()), (1, 1));
    // To the first origin the key is not known: nothing is there to want.
    refused_at_rest(&mut d, |d| {
        assert_eq!(want_at(d, at(0), (there, 1), 3), Err(FillError::Stale));
    });
}

#[test]
fn a_key_under_two_origins_is_two_paths_with_two_versions_and_two_fetches() {
    let (mut d, bytes) = (drive(2, 4, FillSizes::new(4, 8)), body(3, TWO));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let (first, second) = (learn(&mut d, at(0)), learn(&mut d, at(1)));
    assert_ne!(first, second);
    assert_eq!((d.version("a"), d.w.store.paths()), (Some(first), 2));
    // The same block of each, at once: neither waits for the other's.
    let (before, free) = (d.w.server.requests(), d.free_chunks());
    assert!(want(&mut d, at(0), 0, 1).is_ok() && want(&mut d, at(1), 0, 2).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 2));
    assert_eq!((d.fills.held().count(), d.free_chunks()), (2, free - 2));
    assert_eq!(busy(&d), [1, 1], "each at its own store");
    // A version is a path's: under the other origin's it is stale.
    assert_eq!(
        want_at(&mut d, at(0), (second, 1), 3),
        Err(FillError::Stale)
    );
    assert_eq!(want_at(&mut d, at(1), (first, 1), 3), Err(FillError::Stale));
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(answers, [(1, FILLED), (2, FILLED)]);
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(d.fills.counts().blocks(), 2);
    // Two blocks to the store, with the same bytes.
    assert_eq!(d.w.store.memory_blocks(), 2);
    for known in [first, second] {
        assert_eq!(d.cached(known, 0, WHOLE).unwrap(), bytes[..WHOLE]);
        assert_eq!(d.cached(known, 1, WHOLE), None);
    }
}

#[test]
fn an_origin_that_says_the_object_changed_forgets_its_own_path_alone() {
    let mut d = drive(2, 4, FillSizes::new(4, 8));
    let _: Vec<u8> = d.w.put("a", &body(4, TWO));
    let (first, second) = (learn(&mut d, at(0)), learn(&mut d, at(1)));
    assert!(want(&mut d, at(0), 0, 1).is_ok());
    assert_eq!(d.settle(), [(1, FILLED)]);
    // The object changes at the server. The cache is told so through
    // the second origin, of the second origin's path.
    let _: Vec<u8> = d.w.put("a", &body(5, TWO));
    assert!(want(&mut d, at(1), 0, 2).is_ok());
    assert_eq!(d.settle(), [(2, Outcome::Failed(Failure::Changed))]);
    assert_eq!(version(&d, at(1)), None);
    // What it knows and holds of the first origin's stays.
    assert_eq!((version(&d, at(0)), d.w.store.paths()), (Some(first), 1));
    assert!(d.cached(first, 0, WHOLE).is_some());
    assert_eq!(d.cached(second, 0, WHOLE), None);
}

#[test]
fn an_operation_of_the_second_origin_s_store_ends_its_own_fetch() {
    let (mut d, bytes) = (drive(2, 4, FillSizes::new(4, 8)), body(6, TWO));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let (first, second) = (learn(&mut d, at(0)), learn(&mut d, at(1)));
    assert!(want(&mut d, at(0), 0, 1).is_ok() && want(&mut d, at(1), 0, 2).is_ok());
    // Both run to their ends at their stores, and the fills are told of
    // neither yet.
    let mut ended: Vec<(usize, Done)> = Vec::new();
    for _ in 0..STEPS {
        while let Some(one) = d.w.poll_from() {
            ended.push(one);
        }
        if ended.len() == 2 {
            break;
        }
        d.w.step();
    }
    // Each at the store of its path's origin, with its fetch's token:
    // the fetches have the first two places.
    ended.sort_unstable_by_key(|(from, _)| *from);
    let whose: Vec<(usize, u64)> = ended
        .iter()
        .map(|(from, done)| (*from, done.token()))
        .collect();
    assert_eq!(whose, [(0, 0), (1, 2)]);
    assert_eq!((d.fills.in_flight(), d.fills.held().count()), (2, 2));
    // The second origin's first: its fetch ends, and the other goes on.
    assert!(d.fills.on_done(&mut parts(&mut d.w), ended[1].1));
    d.audit();
    assert_eq!((d.fills.in_flight(), d.fills.held().count()), (1, 1));
    assert_eq!(d.fills.next_answer(), Some((2, FILLED)));
    assert_eq!((d.fills.next_answer(), d.fills.waiting()), (None, 1));
    assert_eq!(d.cached(second, 0, WHOLE).unwrap(), bytes[..WHOLE]);
    assert_eq!(d.cached(first, 0, WHOLE), None);
    // It ended once.
    assert!(!d.fills.on_done(&mut parts(&mut d.w), ended[1].1));
    d.audit();
    assert!(d.fills.on_done(&mut parts(&mut d.w), ended[0].1));
    assert_eq!(d.settle(), [(1, FILLED)]);
    assert_eq!(d.cached(first, 0, WHOLE).unwrap(), bytes[..WHOLE]);
    assert_eq!(d.fills.counts().filled(), 4, "two sights, two blocks");
}

/// Fetches in flight, fetches that wait, and the operations at each
/// origin's store.
fn flying(d: &Drive) -> (u32, u32, [usize; 2]) {
    (d.fills.in_flight(), d.fills.queued(), busy(d))
}

/// The origin of each fetch of the test below, in the order they come.
const ORDER: [u16; 5] = [1, 0, 1, 0, 1];

#[test]
fn fetches_of_two_origins_wait_in_one_room_and_start_at_their_own_stores() {
    let mut d = drive(2, 8, FillSizes::new(1, 8).with_room(4));
    let bytes = body(7, TWO);
    let _: Vec<u8> = d.w.put("a", &bytes);
    let (first, second) = (learn(&mut d, at(0)), learn(&mut d, at(1)));
    let before = d.w.server.requests();
    // Two blocks of each, turn about, and a path nobody has seen.
    assert!(want(&mut d, at(1), 0, 0).is_ok() && want(&mut d, at(0), 0, 1).is_ok());
    assert!(want(&mut d, at(1), 1, 2).is_ok() && want(&mut d, at(0), 1, 3).is_ok());
    assert!(sight(&mut d, Path::new(1, b"n"), 4).is_ok());
    // One is sent, through its origin's store; four wait in the one
    // room, whichever origin they are of.
    assert_eq!(flying(&d), (1, 4, [0, 1]));
    assert_eq!((d.fills.waiting(), d.fills.held().count()), (5, 1));
    assert_eq!(d.fills.counts().waited(), 4);
    // It ends, and nothing starts until the fills are polled: then the
    // one that waited longest, through the first origin's store.
    end(&mut d, 1);
    assert_eq!(flying(&d), (0, 4, [0, 0]));
    assert_eq!(d.w.server.requests(), before + 1);
    d.fills.poll(&mut parts(&mut d.w));
    d.audit();
    assert_eq!(flying(&d), (1, 3, [1, 0]));
    // The rest, a turn at a time: one in flight, at the store of its
    // origin, in the order they came.
    for _ in 0..STEPS {
        d.turn();
        let nth = d.answers.len();
        let Some(origin) = ORDER.get(nth) else {
            break;
        };
        let at_store = if *origin == 0 { [1, 0] } else { [0, 1] };
        let left = (ORDER.len() - 1 - nth) as u32;
        assert_eq!(flying(&d), (1, left, at_store), "fetch {nth}");
    }
    let all = [0, 1, 2, 3].map(|tag| (tag, FILLED));
    let answers = d.settle();
    assert_eq!((&answers[..4], answers[4]), (&all[..], (4, GONE)));
    assert_eq!(d.w.server.requests(), before + 5);
    assert_eq!(d.fills.counts().waited(), 4);
    for known in [first, second] {
        assert_eq!(d.cached(known, 0, WHOLE).unwrap(), bytes[..WHOLE]);
        assert_eq!(d.cached(known, 1, WHOLE).unwrap(), bytes[WHOLE..]);
    }
}
