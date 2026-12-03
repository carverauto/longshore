// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A slow fetch raced once: asked a second time after the delay, into a
//! second chunk, the first of the two to end well being the block, and
//! the other running to its end with nobody waiting.

use super::drive::{Drive, WHOLE};
use super::origin::{body, HEARTBEAT_NS, MS, REQUEST_TIMEOUT_NS, STEPS};
use longshore_common::io::Io;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillSizes, Outcome, RACE_FIRST_NS};
use longshore_s3_cache::store::{Path, Version};

const A: Path<'static> = Path::new(0, b"a");
const FILLED: Outcome = Outcome::Filled;
const LOST: Outcome = Outcome::Failed(Failure::Transport);
/// How often the rig's loop turns at least, and so polls the fills: a
/// loop with nothing else to do wakes for its timer.
const TURN: u64 = HEARTBEAT_NS;

/// Fills of `sizes`, which send the origin one request a fetch, beside
/// a store of `chunks` chunks and an object of three blocks at `a` that
/// the cache knows: its version and its bytes.
fn drive(chunks: u32, sizes: FillSizes) -> (Drive, Version, Vec<u8>) {
    let (mut d, bytes) = (
        Drive::new(chunks, sizes.with_attempts(1)),
        body(1, 3 * WHOLE),
    );
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    (d, version, bytes)
}

/// Turn until `met`: how long that took on the backend's clock.
fn until(d: &mut Drive, met: impl Fn(&Drive) -> bool) -> u64 {
    let from = d.w.io.now_ns();
    for _ in 0..STEPS {
        if met(d) {
            return d.w.io.now_ns() - from;
        }
        d.turn();
    }
    panic!("not met in {STEPS} turns");
}

/// What is in flight, what races, and the chunks the fills hold.
fn state(d: &Drive) -> (u32, u32, usize) {
    (
        d.fills.in_flight(),
        d.fills.racing(),
        d.fills.held().count(),
    )
}

#[test]
fn a_straggler_is_asked_a_second_time_and_the_first_to_end_is_the_block() {
    let (mut d, version, bytes) = drive(8, FillSizes::new(4, 16).with_races(2));
    // With nothing to do the rig's loop turns when its timer fires: the
    // block is asked for at such a moment, so that a later one is the
    // moment it is due, to the nanosecond.
    d.turn();
    let (before, asked) = (d.w.server.requests(), d.w.io.now_ns());
    assert_eq!(d.fills.race_after_ns(), RACE_FIRST_NS);
    assert_eq!(d.fills.race_due_ns(), None);
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 1).is_ok());
    // The fills say when they are to be asked.
    assert_eq!(d.fills.race_due_ns(), Some(asked + RACE_FIRST_NS));
    // At the delay, and not before, a second request goes out, into a
    // second chunk.
    let took = until(&mut d, |d| d.fills.racing() == 1);
    assert_eq!(took, RACE_FIRST_NS);
    assert_eq!(d.fills.race_due_ns(), None);
    assert_eq!((state(&d), d.fills.counts().races()), ((1, 1, 2), 1));
    assert!(d.answers.is_empty());
    // The second brings the block: the requests are answered, and the
    // first runs on with its chunk and nobody waiting.
    let _: u64 = until(&mut d, |d| !d.answers.is_empty());
    assert_eq!(core::mem::take(&mut d.answers), [(1, FILLED)]);
    assert_eq!(state(&d), (0, 1, 1));
    assert_eq!(d.cached(version, 0, WHOLE).unwrap(), bytes[..WHOLE]);
    assert_eq!(d.fills.counts().raced(), 1);
    assert!(!d.fills.at_rest());
    // Until the origin's store gives it up: its chunk is free again.
    assert_eq!(d.settle(), []);
    assert!(d.w.io.now_ns() - asked >= REQUEST_TIMEOUT_NS);
    assert_eq!((state(&d), d.free_chunks()), ((0, 0, 0), 7));
    assert_eq!(d.w.server.requests(), before + 2);
    let counts = d.fills.counts();
    assert_eq!((counts.blocks(), counts.filled(), counts.lost()), (1, 2, 0));
}

#[test]
fn a_block_is_never_asked_for_a_third_time() {
    let (mut d, version, _) = drive(8, FillSizes::new(4, 16).with_races(2));
    let (before, asked) = (d.w.server.requests(), d.w.io.now_ns());
    d.w.server.script(Behavior::Stall);
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 1).is_ok());
    let _: u64 = until(&mut d, |d| d.fills.racing() == 1);
    // The first is given up while the second runs: the requests wait
    // for the second, which is the fetch now.
    let _: u64 = until(&mut d, |d| d.fills.racing() == 0);
    assert!(d.w.io.now_ns() - asked < REQUEST_TIMEOUT_NS + 3 * TURN);
    assert_eq!((state(&d), d.answers.len()), ((1, 0, 1), 0));
    // It is not asked again, however long that takes.
    let _: u64 = until(&mut d, |d| {
        assert!(d.fills.racing() == 0 && d.fills.held().count() <= 1);
        !d.answers.is_empty()
    });
    assert_eq!(core::mem::take(&mut d.answers), [(1, LOST)]);
    assert!(d.w.io.now_ns() - asked >= RACE_FIRST_NS + REQUEST_TIMEOUT_NS);
    assert!(d.fills.at_rest());
    assert_eq!((d.cached(version, 0, WHOLE), d.free_chunks()), (None, 8));
    assert_eq!(d.w.server.requests(), before + 2);
    let counts = d.fills.counts();
    assert_eq!((counts.races(), counts.raced(), counts.lost()), (1, 0, 1));
}

/// Fetch the one block of a small object as often as the fills keep
/// times, each in the time the test measures: the delay nine in ten of
/// those are no longer than.
fn warm(d: &mut Drive) -> u64 {
    let _: Vec<u8> = d.w.put("small", &body(9, 900));
    let _: Version = d.learn("small");
    let mut times = Vec::new();
    for tag in 0..64 {
        assert_eq!(d.fills.race_after_ns(), RACE_FIRST_NS);
        assert!(d.want("small", 0, tag).is_ok());
        times.push(until(d, |d| !d.answers.is_empty()));
        assert_eq!(d.settle(), [(tag, FILLED)]);
    }
    times.sort_unstable();
    times[57]
}

#[test]
fn the_delay_is_chosen_from_the_caches_own_fetches() {
    let (mut d, _, _) = drive(8, FillSizes::new(4, 16).with_races(2));
    let delay = warm(&mut d);
    assert_eq!(d.fills.race_after_ns(), delay);
    assert!(delay < MS, "{delay}");
    // Nothing an origin says of when to come again changes it.
    let slow_down = b"HTTP/1.1 503 Slow Down\r\nRetry-After: 120\r\nContent-Length: 0\r\n\r\n";
    d.w.server.script(Behavior::Raw(slow_down));
    assert!(d.want("a", 1, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Failed(Failure::Origin(503)))]);
    assert_eq!(d.fills.race_after_ns(), delay);
    // A straggler is asked again after that delay now.
    let before = d.fills.counts().races();
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 2).is_ok());
    let asked = d.w.io.now_ns();
    assert_eq!(d.fills.race_due_ns(), Some(asked + delay));
    let took = until(&mut d, |d| d.fills.racing() == 1);
    assert!((delay..delay + TURN).contains(&took), "{took} for {delay}");
    assert_eq!(d.fills.counts().races(), before + 1);
    let _: u64 = until(&mut d, |d| !d.answers.is_empty());
    assert_eq!(core::mem::take(&mut d.answers), [(2, FILLED)]);
    assert_eq!(d.settle(), []);
}

#[test]
fn the_first_request_may_still_be_the_one_that_brings_the_block() {
    let (mut d, version, bytes) = drive(8, FillSizes::new(4, 16).with_races(2));
    let delay = warm(&mut d);
    let (before, races) = (d.w.server.requests(), d.fills.counts().races());
    // Three at once: those that need a connection of their own take a
    // little longer than fetches lately did, and one at least is asked
    // for a second time just before it comes.
    for block in 0..3 {
        assert!(d.want("a", block, u64::from(block)).is_ok());
    }
    let took = until(&mut d, |d| d.answers.len() == 3);
    assert!(took > delay && took < 2 * delay, "{took} for {delay}");
    let all = [(0, FILLED), (1, FILLED), (2, FILLED)];
    assert_eq!(core::mem::take(&mut d.answers), all);
    // Each was brought by its first request; the second requests run
    // on, each with its chunk.
    let late: Vec<_> = d.fills.held().collect();
    let raced = late.len() as u32;
    assert!(raced >= 1);
    assert_eq!(state(&d), (0, raced, late.len()));
    let counts = d.fills.counts();
    assert_eq!(
        (counts.races(), counts.raced()),
        (races + u64::from(raced), 0)
    );
    let free = d.free_chunks();
    // They bring their blocks too: those are there already, and the
    // chunks the second requests landed in are free again.
    assert_eq!(d.settle(), []);
    assert_eq!(d.free_chunks(), free + late.len());
    assert_eq!(d.w.server.requests(), before + 3 + u64::from(raced));
    for block in 0..3 {
        let found = d.w.store.find(&mut d.w.x, version, block).unwrap();
        assert!(late.iter().all(|chunk| chunk.buf() != found.buf()));
        let from = block as usize * WHOLE;
        assert_eq!(d.w.io.buf(found.buf())[..WHOLE], bytes[from..from + WHOLE]);
        let _: bool = d.w.store.release(&mut d.w.x, found);
    }
    assert_eq!(d.w.store.memory_blocks(), 4);
}

#[test]
fn a_second_request_goes_beside_the_bound_and_within_its_own() {
    let sizes = FillSizes::new(3, 16).with_races(1).with_room(1);
    let (mut d, _, _) = drive(8, sizes);
    let before = d.w.server.requests();
    for block in 0..3 {
        d.w.server.script(Behavior::Stall);
        assert!(d.want("a", block, u64::from(block)).is_ok());
    }
    assert_eq!(state(&d), (3, 0, 3));
    // As many are in flight as may be, and the one longest in flight is
    // asked again all the same; the others are not, with one second
    // request allowed at a time.
    let _: u64 = until(&mut d, |d| d.fills.racing() == 1);
    assert_eq!(state(&d), (3, 1, 4));
    let _: u64 = until(&mut d, |d| {
        assert!(d.fills.racing() <= 1 && d.fills.held().count() <= 4);
        !d.answers.is_empty()
    });
    assert_eq!(core::mem::take(&mut d.answers), [(0, FILLED)]);
    // Its first request still counts as the one second request there
    // may be, until it ends.
    assert_eq!(state(&d), (2, 1, 3));
    // One second request at a time: none is due while it runs.
    assert_eq!(d.fills.race_due_ns(), None);
    let mut rest = d.settle();
    rest.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(rest, [(1, LOST), (2, LOST)]);
    assert_eq!(d.fills.counts().races(), 1);
    assert_eq!(d.w.server.requests(), before + 4);
}

#[test]
fn a_fetch_that_waits_starts_while_a_second_request_runs_on() {
    let sizes = FillSizes::new(1, 16).with_races(1).with_room(1);
    let (mut d, _, _) = drive(8, sizes);
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 0).is_ok());
    assert!(d.want("a", 1, 1).is_ok());
    assert_eq!((state(&d), d.fills.queued()), ((1, 0, 1), 1));
    // The second request does not take the turn of the one that waits,
    // nor does that one keep it from being sent.
    let _: u64 = until(&mut d, |d| d.fills.racing() == 1);
    assert_eq!((state(&d), d.fills.queued()), ((1, 1, 2), 1));
    let _: u64 = until(&mut d, |d| d.answers.len() == 2);
    assert_eq!(core::mem::take(&mut d.answers), [(0, FILLED), (1, FILLED)]);
    // The request that lost is still in flight.
    assert_eq!((state(&d), d.fills.queued()), ((0, 1, 1), 0));
    assert_eq!(d.settle(), []);
}

#[test]
fn with_no_chunk_for_it_a_second_request_is_not_sent() {
    let (mut d, _, _) = drive(1, FillSizes::new(1, 16).with_races(1));
    let before = d.w.server.requests();
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 1).is_ok());
    assert_eq!(d.settle(), [(1, LOST)]);
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!((d.fills.counts().races(), d.free_chunks()), (0, 1));
}

#[test]
fn nothing_is_raced_unless_the_fills_are_planned_to() {
    let (mut d, _, _) = drive(8, FillSizes::new(4, 16));
    let before = d.w.server.requests();
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 1).is_ok());
    let _: u64 = until(&mut d, |d| {
        assert_eq!(d.fills.racing(), 0);
        !d.answers.is_empty()
    });
    assert_eq!(d.settle(), [(1, LOST)]);
    assert_eq!(
        (d.w.server.requests(), d.fills.counts().races()),
        (before + 1, 0)
    );
}

#[test]
fn the_first_sight_of_a_path_is_not_raced() {
    let (mut d, _, _) = drive(8, FillSizes::new(4, 16).with_races(2));
    let _: Vec<u8> = d.w.put("b", &body(2, 900));
    let before = d.w.server.requests();
    d.w.server.script(Behavior::Stall);
    assert!(d.sight("b", 1).is_ok());
    assert_eq!(d.settle(), [(1, LOST)]);
    assert_eq!(
        (d.w.server.requests(), d.fills.counts().races()),
        (before + 1, 0)
    );
}

#[test]
fn a_block_of_a_version_the_path_left_is_not_asked_for_again() {
    let (mut d, _, _) = drive(8, FillSizes::new(4, 16).with_races(2));
    let before = d.w.server.requests();
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 1).is_ok());
    let other = (&b"\"another\""[..], 3 * WHOLE as u64);
    let new = d.w.store.learn(&mut d.w.x, A, other, 0).unwrap();
    assert_eq!(d.settle(), [(1, LOST)]);
    assert_eq!(
        (d.w.server.requests(), d.fills.counts().races()),
        (before + 1, 0)
    );
    assert_eq!(d.version("a"), Some(new));
}

#[test]
fn a_second_request_that_finds_the_object_changed_ends_the_fetch() {
    let (mut d, old, _) = drive(8, FillSizes::new(4, 16).with_races(2));
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 1).is_ok());
    // The object changes while the first request hangs.
    let _: Vec<u8> = d.w.put("a", &body(7, 3 * WHOLE));
    let _: u64 = until(&mut d, |d| !d.answers.is_empty());
    let changed = Outcome::Failed(Failure::Changed);
    assert_eq!(core::mem::take(&mut d.answers), [(1, changed)]);
    // Told at once, with the first still in flight; the path is
    // forgotten.
    assert_eq!(state(&d), (0, 1, 1));
    assert_eq!((d.w.store.known(A), d.fills.counts().changed()), (None, 1));
    assert_eq!(d.settle(), []);
    assert_eq!((d.cached(old, 0, WHOLE), d.free_chunks()), (None, 8));
}
