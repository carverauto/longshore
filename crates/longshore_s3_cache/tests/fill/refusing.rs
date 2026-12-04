// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Requests the fills refuse for what they ask, or for what there is to
//! fetch with: nothing is sent for one, nobody waits for it, and no
//! chunk and no claim stays taken.

use super::drive::{parts, Drive, WHOLE};
use super::origin::{self, body, BLOCK, REQUESTS, STEPS};
use super::origins;
use longshore_s3::s3::{SubmitError, S3};
use longshore_s3_cache::fill::{Failure, FillError, FillSizes, Outcome};
use longshore_s3_cache::store::{Path, KEY_MOST};

/// Three blocks, the last one short.
const THREE: usize = 2 * WHOLE + 1000;
/// Turns in which a request that was sent would have reached the origin.
const TURNS: u32 = 40;
pub const GONE: Outcome = Outcome::Failed(Failure::Origin(404));

/// What a refusal leaves as it was: the requests the origin received,
/// the fetches in flight and those ever started, the requests that
/// wait, and the chunks nobody holds.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Marks {
    requests: u64,
    started: u64,
    in_flight: u32,
    waiting: u32,
    free: usize,
}

pub fn marks(d: &Drive) -> Marks {
    let counts = d.fills.counts();
    Marks {
        requests: d.w.server.requests(),
        started: counts.blocks() + counts.sights(),
        in_flight: d.fills.in_flight(),
        waiting: d.fills.waiting(),
        free: d.free_chunks(),
    }
}

/// What `asks` asks of `d` is refused: it starts no fetch, nobody waits
/// for it, and no chunk stays taken.
pub fn refused(d: &mut Drive, asks: impl FnOnce(&mut Drive)) {
    let before = marks(d);
    asks(d);
    d.audit();
    assert_eq!(marks(d), before, "a refusal left something behind");
}

/// The same of fills at rest, where nothing else is sent: the origin
/// receives nothing, however long it is given, and nobody is answered.
pub fn refused_at_rest(d: &mut Drive, asks: impl FnOnce(&mut Drive)) {
    assert!(d.fills.at_rest() && d.answers.is_empty());
    let before = marks(d);
    refused(d, asks);
    for _ in 0..TURNS {
        d.turn();
    }
    assert_eq!(marks(d), before, "something came of a refusal");
    assert!(d.fills.at_rest() && d.answers.is_empty());
}

/// Step until `n` fetches have ended, each handed to the fills, and
/// take no answer.
pub fn end(d: &mut Drive, n: u32) {
    let mut left = n;
    for _ in 0..STEPS {
        while let Some(done) = d.w.poll() {
            assert!(d.fills.on_done(&mut parts(&mut d.w), done), "{done:?}");
            d.audit();
            left -= 1;
        }
        if left == 0 {
            return;
        }
        d.w.step();
    }
    panic!("{left} of {n} fetches did not end in {STEPS} steps");
}

fn drive() -> Drive {
    Drive::new(4, FillSizes::new(4, 8))
}

#[test]
fn a_key_the_fills_do_not_keep_is_refused() {
    let mut d = Drive::new(4, FillSizes::new(4, 8).with_key_max(4));
    let _: Vec<u8> = d.w.put("abcd", &body(1, 100));
    // A key as long as the fills keep is taken, sighted and fetched.
    let version = d.learn("abcd");
    assert!(d.want("abcd", 0, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    // The store keeps longer keys than these fills, and keys that are
    // no text: a block of such a path is refused for its key alone.
    let (long, odd) = (Path::new(0, b"abcde"), Path::new(0, &[b'a', 0xff]));
    let object: (&[u8], u64) = (b"\"etag\"", 100);
    let longer = d.w.store.learn(&mut d.w.x, long, object, 0).unwrap();
    let other = d.w.store.learn(&mut d.w.x, odd, object, 0).unwrap();
    refused_at_rest(&mut d, |d| {
        assert_eq!(d.sight("", 2), Err(FillError::Key));
        assert_eq!(d.want_at("", (version, 0), 2), Err(FillError::Key));
        assert_eq!(d.sight("abcde", 2), Err(FillError::Key));
        assert_eq!(d.want_at("abcde", (longer, 0), 2), Err(FillError::Key));
        let seen = d.fills.sight(&mut parts(&mut d.w), odd, 2);
        assert_eq!(seen, Err(FillError::Key));
        let wanted = d.fills.want(&mut parts(&mut d.w), odd, (other, 0), 2);
        assert_eq!(wanted, Err(FillError::Key));
    });
}

#[test]
fn a_version_the_path_is_not_at_is_stale() {
    // Two origins, each with a store: a path of either can be fetched.
    let mut d = origins::drive(2, 4, FillSizes::new(4, 8));
    let now = body(3, THREE);
    let _: Vec<u8> = d.w.put("a", &body(1, THREE));
    let _: Vec<u8> = d.w.put("b", &body(2, THREE));
    let (a, b) = (d.learn("a"), d.learn("b"));
    refused_at_rest(&mut d, |d| {
        // A path the store does not know: no object's, and the same
        // key at the other origin, which nobody has asked about.
        assert_eq!(d.want_at("c", (a, 0), 1), Err(FillError::Stale));
        let elsewhere = Path::new(1, b"a");
        let wanted = d.fills.want(&mut parts(&mut d.w), elsewhere, (a, 0), 1);
        assert_eq!(wanted, Err(FillError::Stale));
        // The version of another path.
        assert_eq!(d.want_at("a", (b, 0), 1), Err(FillError::Stale));
        assert_eq!(d.want_at("b", (a, 0), 1), Err(FillError::Stale));
    });
    // The object changes and is learned anew: the version it had is
    // none of the path's any more.
    let _: Vec<u8> = d.w.put("a", &now);
    let newer = d.learn("a");
    assert_ne!(newer, a);
    refused_at_rest(&mut d, |d| {
        assert_eq!(d.want_at("a", (a, 0), 1), Err(FillError::Stale));
    });
    assert!(d.want_at("a", (newer, 0), 2).is_ok());
    assert_eq!(d.settle(), [(2, Outcome::Filled)]);
    assert_eq!(d.cached(newer, 0, WHOLE).unwrap(), now[..WHOLE]);
    // A path the store forgot.
    assert!(d.w.store.forget(&mut d.w.x, Path::new(0, b"b")));
    refused_at_rest(&mut d, |d| {
        assert_eq!(d.want_at("b", (b, 0), 1), Err(FillError::Stale));
    });
}

#[test]
fn a_block_past_the_last_is_none() {
    let mut d = drive();
    let _: Vec<u8> = d.w.put("a", &body(1, THREE));
    // An object that ends with a whole block.
    let _: Vec<u8> = d.w.put("b", &body(2, 2 * WHOLE));
    let (a, b) = (d.learn("a"), d.learn("b"));
    refused_at_rest(&mut d, |d| {
        assert_eq!(d.want("a", 3, 1), Err(FillError::NoSuchBlock));
        assert_eq!(d.want("a", u32::MAX, 1), Err(FillError::NoSuchBlock));
        assert_eq!(d.want("b", 2, 1), Err(FillError::NoSuchBlock));
    });
    // The last block of each is one.
    assert!(d.want("a", 2, 2).is_ok() && d.want("b", 1, 3).is_ok());
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(answers, [(2, Outcome::Filled), (3, Outcome::Filled)]);
    assert!(d.cached(a, 2, 1000).is_some() && d.cached(b, 1, WHOLE).is_some());
}

#[test]
fn with_no_chunk_to_fetch_into_a_block_is_not_fetched() {
    let (mut d, bytes) = (Drive::new(1, FillSizes::new(4, 8)), body(4, THREE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    let before = d.w.server.requests();
    assert_eq!(d.free_chunks(), 1);
    assert!(d.want("a", 0, 1).is_ok());
    assert_eq!(d.free_chunks(), 0);
    // The one chunk is the first fetch's.
    refused(&mut d, |d| {
        assert_eq!(d.want("a", 1, 2), Err(FillError::Chunk));
    });
    assert_eq!(d.w.store.counts().uncached(), 1);
    // A request for the block in flight needs no chunk.
    assert!(d.want("a", 0, 3).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Filled), (3, Outcome::Filled)]);
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!(d.cached(version, 0, WHOLE).unwrap(), bytes[..WHOLE]);
    // With the fetch ended the store has a block to evict for the next:
    // the block refused, its claim given back, is fetched.
    assert!(d.want("a", 1, 4).is_ok());
    assert_eq!(d.settle(), [(4, Outcome::Filled)]);
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(
        d.cached(version, 1, WHOLE).unwrap(),
        bytes[WHOLE..2 * WHOLE]
    );
    assert_eq!(d.cached(version, 0, WHOLE), None);
}

/// As many operations as the rig's client takes at once.
const AT_ONCE: u32 = REQUESTS + 1;
const BUSY: FillError = FillError::Refused(SubmitError::Busy);

#[test]
fn a_block_the_origin_s_store_takes_no_request_for_is_refused() {
    let mut d = Drive::new(16, FillSizes::new(16, 32));
    let bytes = body(5, (AT_ONCE as usize + 1) * WHOLE);
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    let (before, free) = (d.w.server.requests(), d.free_chunks());
    for block in 0..AT_ONCE {
        assert!(d.want("a", block, u64::from(block)).is_ok());
    }
    assert_eq!(d.fills.in_flight(), AT_ONCE);
    assert_eq!(d.free_chunks(), free - AT_ONCE as usize);
    // The chunk taken for it is given back, and its claim.
    refused(&mut d, |d| assert_eq!(d.want("a", AT_ONCE, 99), Err(BUSY)));
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    let all: Vec<_> = (0..AT_ONCE)
        .map(|tag| (u64::from(tag), Outcome::Filled))
        .collect();
    assert_eq!(answers, all);
    assert_eq!(d.w.server.requests(), before + u64::from(AT_ONCE));
    assert_eq!(d.cached(version, AT_ONCE, WHOLE), None);
    // Nothing is left of the refusal: the block is fetched when asked
    // for again.
    assert!(d.want("a", AT_ONCE, 100).is_ok());
    assert_eq!(d.settle(), [(100, Outcome::Filled)]);
    assert_eq!(d.w.server.requests(), before + u64::from(AT_ONCE) + 1);
    let last = AT_ONCE as usize * WHOLE;
    assert_eq!(d.cached(version, AT_ONCE, WHOLE).unwrap(), bytes[last..]);
}

#[test]
fn a_sight_the_origin_s_store_takes_no_request_for_is_refused() {
    let mut d = Drive::new(4, FillSizes::new(16, 32));
    let keys: Vec<String> = (0..=AT_ONCE).map(|k| format!("k{k}")).collect();
    for (tag, key) in keys[..AT_ONCE as usize].iter().enumerate() {
        assert!(d.sight(key, tag as u64).is_ok());
    }
    assert_eq!(d.fills.in_flight(), AT_ONCE);
    let last = &keys[AT_ONCE as usize];
    refused(&mut d, |d| assert_eq!(d.sight(last, 99), Err(BUSY)));
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    let all: Vec<_> = (0..AT_ONCE).map(|tag| (u64::from(tag), GONE)).collect();
    assert_eq!(answers, all);
    assert_eq!(d.w.server.requests(), u64::from(AT_ONCE));
    // The path is asked about when a request needs it again.
    assert!(d.sight(last, 100).is_ok());
    assert_eq!(d.settle(), [(100, GONE)]);
    assert_eq!(d.w.server.requests(), u64::from(AT_ONCE) + 1);
}

#[test]
fn a_store_that_receives_more_than_a_block_fills_no_cache() {
    let mut d = drive();
    assert_eq!(d.w.origins[0].buffer_size(), BLOCK, "the rig's client");
    // The store knows the path without a word to the origin.
    let path = Path::new(0, b"a");
    let object: (&[u8], u64) = (b"\"etag\"", 3 * u64::from(BLOCK));
    let version = d.w.store.learn(&mut d.w.x, path, object, 0).unwrap();
    // A client that would write two blocks into a chunk of one. It is
    // never started: the fills refuse before they ask it for anything.
    d.w.origins[0] = S3::new(origin::client(&d.w.limits, 2 * BLOCK));
    assert_eq!(d.w.origins[0].buffer_size(), 2 * BLOCK);
    refused(&mut d, |d| {
        assert_eq!(d.want_at("a", (version, 0), 1), Err(FillError::Buffer));
    });
    assert!(d.fills.at_rest() && d.fills.next_answer().is_none());
    assert_eq!(
        (d.w.origins[0].in_progress(), d.w.server.requests()),
        (0, 0)
    );
}

#[test]
fn what_the_origin_s_store_cannot_send_is_refused_by_it() {
    let mut d = drive();
    let unsent = FillError::Refused(SubmitError::BadKey);
    // A key the fills keep, and longer than the origin's store sends
    // once percent-encoded: each space takes three encoded bytes.
    const ENCODED_KEY_MAX: usize = 1024;
    let spaces = ENCODED_KEY_MAX / 3;
    let (most, over) = (" ".repeat(spaces), " ".repeat(spaces + 1));
    assert!(over.len() < KEY_MOST as usize, "a key the fills keep");
    // An ETag the store knows the object by that is no header's value.
    let path = Path::new(0, b"a");
    let object: (&[u8], u64) = (&[1, 2], 100);
    let version = d.w.store.learn(&mut d.w.x, path, object, 0).unwrap();
    refused_at_rest(&mut d, |d| {
        assert_eq!(d.sight(&over, 1), Err(unsent));
        assert_eq!(d.want_at("a", (version, 0), 1), Err(unsent));
    });
    assert_eq!(d.w.server.requests(), 0);
    // The longest key the origin's store sends is asked about. The
    // rig's origin reads no target that long, and says so itself.
    assert!(d.sight(&most, 2).is_ok());
    assert_eq!(d.fills.in_flight(), 1);
    let answers = d.settle();
    let asked = [(2, Outcome::Failed(Failure::Origin(400)))];
    assert_eq!(
        (answers.as_slice(), d.w.origins[0].connects()),
        (&asked[..], 1)
    );
}
