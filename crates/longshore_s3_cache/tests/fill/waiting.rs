// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The bound on fetches in flight, and the room behind it: a burst of
//! misses goes out at the bound's number, the rest in the order they
//! came as others end, and past the room a request is refused.

use super::drive::{parts, Drive, WHOLE};
use super::origin::body;
use longshore_s3_cache::fill::{Failure, FillError, FillSizes, Outcome};
use longshore_s3_cache::store::{Path, Version};

const A: Path<'static> = Path::new(0, b"a");
const FILLED: Outcome = Outcome::Filled;

/// Fills of `sizes` beside a store of eight chunks and an object of six
/// blocks at `a` that the cache knows: its version and its bytes.
fn drive(sizes: FillSizes) -> (Drive, Version, Vec<u8>) {
    let (mut d, bytes) = (Drive::new(8, sizes), body(1, 6 * WHOLE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    (d, version, bytes)
}

/// What is in flight, what waits, and the chunks the fills hold.
fn state(d: &Drive) -> (u32, u32, usize) {
    (
        d.fills.in_flight(),
        d.fills.queued(),
        d.fills.held().count(),
    )
}

#[test]
fn a_burst_of_misses_goes_out_at_the_bound() {
    let (mut d, version, bytes) = drive(FillSizes::new(2, 16).with_room(4));
    let before = d.w.server.requests();
    for block in 0..6 {
        assert!(d.want("a", block, u64::from(block)).is_ok());
    }
    // Two are sent; four wait, hold no chunk and have sent nothing.
    assert_eq!(state(&d), (2, 4, 2));
    let counts = d.fills.counts();
    assert_eq!((counts.blocks(), counts.waited()), (2, 4));
    let mut most = 0;
    while !d.fills.at_rest() {
        d.turn();
        most = most.max(d.fills.in_flight());
        assert!(d.fills.held().count() <= 2);
    }
    assert_eq!(most, 2);
    let mut answers = core::mem::take(&mut d.answers);
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    let all: Vec<(u64, Outcome)> = (0..6).map(|tag| (tag, FILLED)).collect();
    assert_eq!(answers, all);
    assert_eq!(d.w.server.requests(), before + 6);
    assert_eq!((d.fills.counts().blocks(), d.fills.queued()), (6, 0));
    for block in 0..6 {
        let from = block as usize * WHOLE;
        let cached = d.cached(version, block, WHOLE).unwrap();
        assert_eq!(cached, bytes[from..from + WHOLE], "block {block}");
    }
}

#[test]
fn fetches_start_in_the_order_they_came() {
    let (mut d, _, _) = drive(FillSizes::new(1, 16).with_room(5));
    // Neither the order of the blocks nor that of their places.
    let order = [3, 0, 4, 1, 5, 2];
    for (tag, block) in order.into_iter().enumerate() {
        assert!(d.want("a", block, tag as u64).is_ok());
    }
    assert_eq!(state(&d), (1, 5, 1));
    // One at a time: they end in the order they started.
    let all: Vec<(u64, Outcome)> = (0..6).map(|tag| (tag, FILLED)).collect();
    assert_eq!(d.settle(), all);
}

#[test]
fn the_room_to_wait_is_bounded() {
    let (mut d, _, _) = drive(FillSizes::new(1, 16).with_room(2));
    let _: Vec<u8> = d.w.put("b", &body(2, 900));
    let before = d.w.server.requests();
    for block in 0..3 {
        assert!(d.want("a", block, u64::from(block)).is_ok());
    }
    assert_eq!(state(&d), (1, 2, 1));
    // One more block, or path, would have to wait where there is no
    // room: refused, and nobody is disturbed.
    assert_eq!(d.want("a", 3, 9).err(), Some(FillError::Fills));
    assert_eq!(d.sight("b", 9).err(), Some(FillError::Fills));
    assert_eq!((state(&d), d.fills.waiting()), ((1, 2, 1), 3));
    // A request for a block that waits, or is in flight, takes no room.
    assert!(d.want("a", 2, 3).is_ok());
    assert!(d.want("a", 0, 4).is_ok());
    assert_eq!((state(&d), d.fills.waiting()), ((1, 2, 1), 5));
    let answers = d.settle();
    let all = [
        (0, FILLED),
        (4, FILLED),
        (1, FILLED),
        (2, FILLED),
        (3, FILLED),
    ];
    assert_eq!(answers, all);
    assert_eq!(d.w.server.requests(), before + 3);
    // With the room empty again, there is room.
    assert!(d.want("a", 3, 5).is_ok());
    assert!(d.sight("b", 6).is_ok());
    assert_eq!(state(&d), (1, 1, 1));
    assert_eq!(d.settle(), [(5, FILLED), (6, FILLED)]);
}

#[test]
fn a_path_waits_its_turn_to_be_seen() {
    let (mut d, _, _) = drive(FillSizes::new(1, 16).with_room(2));
    let _: Vec<u8> = d.w.put("b", &body(2, 900));
    assert!(d.want("a", 0, 0).is_ok());
    // The question waits behind the block; a second request for the
    // path waits with it, and asks nothing of its own.
    assert!(d.sight("b", 1).is_ok());
    assert!(d.sight("b", 2).is_ok());
    assert_eq!((state(&d), d.fills.counts().sights()), ((1, 1, 1), 1));
    assert_eq!(d.version("b"), None);
    assert_eq!(d.settle(), [(0, FILLED), (1, FILLED), (2, FILLED)]);
    assert!(d.version("b").is_some());
    assert_eq!(d.fills.counts().sights(), 2);
}

#[test]
fn none_overtakes_one_that_waits() {
    let (mut d, _, _) = drive(FillSizes::new(2, 16).with_room(2));
    for block in 0..3 {
        assert!(d.want("a", block, u64::from(block)).is_ok());
    }
    // One of the two in flight ends, and the fills are not yet asked to
    // start what waits.
    let done = d.w.done();
    assert!(d.fills.on_done(&mut parts(&mut d.w), done));
    assert_eq!(state(&d), (1, 1, 1));
    // A block that comes now could be sent, and waits behind the one
    // that came before it.
    assert!(d.want("a", 3, 3).is_ok());
    assert_eq!(state(&d), (1, 2, 1));
    d.fills.poll(&mut parts(&mut d.w));
    d.audit();
    assert_eq!(state(&d), (2, 1, 2));
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    let all: Vec<(u64, Outcome)> = (0..4).map(|tag| (tag, FILLED)).collect();
    assert_eq!(answers, all);
}

#[test]
fn a_fetch_whose_version_the_path_left_while_it_waited_is_not_sent() {
    let (mut d, _, _) = drive(FillSizes::new(1, 16).with_room(2));
    let before = d.w.server.requests();
    assert!(d.want("a", 0, 0).is_ok());
    assert!(d.want("a", 1, 1).is_ok());
    // The cache learns another version while one fetch runs and one
    // waits.
    let other = (&b"\"another\""[..], 6 * WHOLE as u64);
    let new = d.w.store.learn(&mut d.w.x, A, other, 0).unwrap();
    let changed = Outcome::Failed(Failure::Changed);
    assert_eq!(d.settle(), [(0, changed), (1, changed)]);
    // The one that waited asked the origin nothing.
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!((d.version("a"), d.fills.counts().blocks()), (Some(new), 1));
    assert_eq!(d.fills.counts().changed(), 2);
    assert_eq!(d.free_chunks(), 8);
}

#[test]
fn a_fetch_with_no_chunk_when_its_turn_comes_is_told_so() {
    let sizes = FillSizes::new(1, 16).with_room(2);
    let (mut d, bytes) = (Drive::new(1, sizes), body(3, 2 * WHOLE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    assert!(d.want("a", 0, 0).is_ok());
    assert!(d.want("a", 1, 1).is_ok());
    let done = d.w.done();
    assert!(d.fills.on_done(&mut parts(&mut d.w), done));
    // The one chunk holds the first block, and a reader holds it.
    let reader = d.w.store.find(&mut d.w.x, version, 0).unwrap();
    d.fills.poll(&mut parts(&mut d.w));
    d.fills.audit(&d.w.x).expect("the fills' books");
    let held = [reader];
    d.w.store.audit(&d.w.x, &held).expect("the store's books");
    assert_eq!(state(&d), (0, 0, 0));
    let unkept = Outcome::Failed(Failure::Unkept);
    assert_eq!(d.fills.next_answer(), Some((0, FILLED)));
    assert_eq!(d.fills.next_answer(), Some((1, unkept)));
    assert_eq!(d.fills.next_answer(), None);
    assert_eq!(d.fills.counts().unkept(), 1);
    let _: bool = d.w.store.release(&mut d.w.x, reader);
    // With the reader gone the block is fetched.
    assert!(d.want("a", 1, 2).is_ok());
    assert_eq!(d.settle(), [(2, FILLED)]);
    assert_eq!(d.cached(version, 1, WHOLE).unwrap(), bytes[WHOLE..]);
}

#[test]
fn a_fetch_nobody_waits_for_still_takes_its_turn() {
    let (mut d, version, bytes) = drive(FillSizes::new(1, 16).with_room(2));
    assert!(d.want("a", 0, 0).is_ok());
    let waiter = d.want("a", 1, 1).unwrap();
    assert!(d.fills.leave(waiter));
    assert_eq!((state(&d), d.fills.waiting()), ((1, 1, 1), 1));
    assert_eq!(d.settle(), [(0, FILLED)]);
    assert_eq!(
        d.cached(version, 1, WHOLE).unwrap(),
        bytes[WHOLE..2 * WHOLE]
    );
}
