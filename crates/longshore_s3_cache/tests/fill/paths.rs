// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A trace hash for every path of the fills. Each path a fetch can take
//! is one small run on the simulator, which hashes every completion it
//! delivers: a run replays, to the same hash, time, answers and counts;
//! it ends with the answers its path is for, after as many requests as
//! the path costs the origin; and it is no other path's run, since no
//! two have the same hash, but for the one pair that differs in nothing
//! the backend delivers ([`ONE_RUN`]).

use super::drive::{Drive, WHOLE};
use super::origin::{body, MS, REQUEST_TIMEOUT_NS};
use super::paths_objects::{
    a_burst, a_first_sight, a_late_turn, another_etag, changed, gone, no_etag, no_object,
    two_origins,
};
use longshore_common::io::Io;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillCounts, FillSizes, Outcome, RACE_FIRST_NS};
use longshore_s3_cache::store::{Path, Version};
use std::collections::HashMap;

pub const CHUNKS: u32 = 8;
/// The last block of an object of [`THREE`] bytes.
pub const TAIL: usize = 1000;
/// Three blocks, the last one short.
pub const THREE: usize = 2 * WHOLE + TAIL;
pub const A: Path<'static> = Path::new(0, b"a");
pub const FILLED: Outcome = Outcome::Filled;
const CHANGED: Outcome = Outcome::Failed(Failure::Changed);
const GONE: Outcome = Outcome::Failed(Failure::Origin(404));
const WRONG: Outcome = Outcome::Failed(Failure::Body);
const LOST: Outcome = Outcome::Failed(Failure::Transport);
/// Every block of an object of five, in the order they are asked for.
const FIVE_FILLED: [(u64, Outcome); 5] = [
    (0, FILLED),
    (1, FILLED),
    (2, FILLED),
    (3, FILLED),
    (4, FILLED),
];
/// Fills that send a request as often as the origin's store does.
pub const SIZES: FillSizes = FillSizes::new(8, 16);
/// Fills that send the origin one request a fetch.
pub const ONCE: FillSizes = SIZES.with_attempts(1);
/// The same, a slow fetch asked for a second time.
const RACED: FillSizes = ONCE.with_races(1);
/// One fetch in flight, and room for four to wait.
pub const ROOM: FillSizes = FillSizes::new(1, 16).with_room(4);
/// The middle block of an object of three, asked by its range; and the
/// one block of a small object, asked without one.
const RANGE: (usize, u32) = (THREE, 1);
const SMALL: (usize, u32) = (900, 0);

/// What a run came to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Run {
    /// The simulator's hash of every completion it delivered.
    pub hash: u64,
    /// The backend's time at the end.
    pub now: u64,
    /// Every answer taken since the fills last settled, in the order
    /// they came.
    pub answers: Vec<(u64, Outcome)>,
    pub counts: FillCounts,
    /// Requests the origin received since the run's mark.
    pub sent: u64,
    /// How long the fills took to come to rest since the run's mark.
    pub took: u64,
    /// Blocks memory holds at the end.
    pub blocks: usize,
}

/// Where a path begins: the requests the origin has received, and the
/// backend's time.
pub fn mark(d: &Drive) -> (u64, u64) {
    (d.w.server.requests(), d.w.io.now_ns())
}

/// Turn until the fills are at rest, with no chunk leaked: the run of a
/// path that began at `from`.
pub fn rest(d: &mut Drive, (requests, asked): (u64, u64)) -> Run {
    let answers = d.settle();
    let blocks = d.w.store.memory_blocks();
    assert_eq!(d.fills.held().count(), 0, "a chunk the fills kept");
    let chunks = d.w.config.memory() as usize;
    assert_eq!(d.free_chunks() + blocks, chunks, "a chunk leaked");
    Run {
        hash: d.w.io.trace_hash(),
        now: d.w.io.now_ns(),
        answers,
        counts: d.fills.counts(),
        sent: d.w.server.requests() - requests,
        took: d.w.io.now_ns() - asked,
        blocks,
    }
}

/// Fills of `sizes` beside an object of `len` bytes at `a` that the
/// cache knows: its version and its bytes.
pub fn known(sizes: FillSizes, len: usize) -> (Drive, Version, Vec<u8>) {
    let (mut d, bytes) = (Drive::new(CHUNKS, sizes), body(1, len));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    (d, version, bytes)
}

/// Request 1 wants block `block` of an object of `len` bytes while the
/// origin treats its next requests as `scripted`. Filled, the block is
/// the object's bytes; else nothing is entered. The path stays known.
fn fetch(sizes: FillSizes, (len, block): (usize, u32), scripted: &[Behavior]) -> Run {
    let (mut d, version, bytes) = known(sizes, len);
    for behavior in scripted {
        d.w.server.script(*behavior);
    }
    let from = mark(&d);
    assert!(d.want("a", block, 1).is_ok());
    let run = rest(&mut d, from);
    let first = block as usize * WHOLE;
    let wanted = &bytes[first..len.min(first + WHOLE)];
    let cached = d.cached(version, block, wanted.len());
    if run.answers == [(1, FILLED)] {
        assert_eq!((cached.as_deref(), run.blocks), (Some(wanted), 1));
    } else {
        assert_eq!((cached, run.blocks), (None, 0));
    }
    assert_eq!(d.version("a"), Some(version));
    run
}

fn a_range() -> Run {
    fetch(SIZES, RANGE, &[])
}

fn a_whole_object() -> Run {
    fetch(SIZES, SMALL, &[])
}

fn damaged() -> Run {
    // Damage in transit, which the origin's checksum of the object shows.
    let run = fetch(ONCE, SMALL, &[Behavior::FlipBit(5)]);
    assert_eq!(run.counts.wrong(), 1);
    run
}

fn damaged_again() -> Run {
    // The origin's store asks again by itself, and the bytes are right.
    fetch(SIZES, SMALL, &[Behavior::FlipBit(5)])
}

fn a_stall_raced() -> Run {
    let run = fetch(RACED, RANGE, &[Behavior::Stall]);
    let counts = run.counts;
    assert_eq!((counts.races(), counts.raced(), counts.lost()), (1, 1, 0));
    // The request that hung ran to its end with nobody waiting.
    assert!(run.took >= REQUEST_TIMEOUT_NS, "{}", run.took);
    run
}

fn two_stalls() -> Run {
    let run = fetch(RACED, RANGE, &[Behavior::Stall; 2]);
    let counts = run.counts;
    assert_eq!((counts.races(), counts.raced(), counts.lost()), (1, 0, 1));
    assert!(run.took >= RACE_FIRST_NS + REQUEST_TIMEOUT_NS);
    run
}

fn a_reset_once() -> Run {
    fetch(ONCE, RANGE, &[Behavior::CloseBeforeResponse])
}

fn a_reset_again() -> Run {
    fetch(SIZES, RANGE, &[Behavior::CloseBeforeResponse])
}

fn short_once() -> Run {
    fetch(ONCE, RANGE, &[Behavior::TruncateBody])
}

fn short_again() -> Run {
    fetch(SIZES, RANGE, &[Behavior::TruncateBody])
}

fn half_the_range() -> Run {
    // A success, and so not sent again: but not of the bytes asked for.
    let run = fetch(SIZES, RANGE, &[Behavior::HalfRange]);
    assert_eq!(run.counts.wrong(), 1);
    run
}

/// The whole object for a range, three blocks for one: more than a
/// chunk takes. The blocks beside the one asked for are cached, and
/// stay the object's bytes.
fn whole_for_a_range() -> Run {
    let (mut d, version, bytes) = known(SIZES, THREE);
    assert!(d.want("a", 0, 8).is_ok() && d.want("a", 2, 9).is_ok());
    let mut beside = d.settle();
    beside.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(beside, [(8, FILLED), (9, FILLED)]);
    d.w.server.script(Behavior::IgnoreRange);
    let from = mark(&d);
    assert!(d.want("a", 1, 1).is_ok());
    let run = rest(&mut d, from);
    assert_eq!((d.cached(version, 1, WHOLE), run.blocks), (None, 2));
    assert_eq!(d.cached(version, 0, WHOLE).unwrap(), bytes[..WHOLE]);
    assert_eq!(d.cached(version, 2, TAIL).unwrap(), bytes[2 * WHOLE..]);
    assert_eq!((d.version("a"), run.counts.lost()), (Some(version), 1));
    run
}

fn a_503_again() -> Run {
    fetch(SIZES, RANGE, &[Behavior::Status(503)])
}

fn a_500_once() -> Run {
    fetch(ONCE, RANGE, &[Behavior::Status(500)])
}

fn a_deadline() -> Run {
    let run = fetch(ONCE.with_within_ns(50 * MS), RANGE, &[Behavior::Stall]);
    // At the fills' deadline, long before the client's own.
    let within = 50 * MS..REQUEST_TIMEOUT_NS / 2;
    assert!(within.contains(&run.took), "{}", run.took);
    run
}

/// The answers a path is for, in the order they come.
type Answers = &'static [(u64, Outcome)];
/// A path: its name, its run, its answers, and the requests it costs
/// the origin.
type Scenario = (&'static str, fn() -> Run, Answers, u64);

const ONE_FILLED: Answers = &[(1, FILLED)];
const ONE_LOST: Answers = &[(1, LOST)];
const ONE_WRONG: Answers = &[(1, WRONG)];
const ONE_CHANGED: Answers = &[(1, CHANGED)];
const ONE_GONE: Answers = &[(1, GONE)];
const ONE_REFUSED: Answers = &[(1, Outcome::Failed(Failure::Origin(500)))];
/// The first block of another object, then the one that waited.
const LATE: Answers = &[(0, FILLED), (1, CHANGED)];

const SCENARIOS: [Scenario; 24] = [
    ("a range filled", a_range, ONE_FILLED, 1),
    ("a whole object filled", a_whole_object, ONE_FILLED, 1),
    ("a whole object damaged", damaged, ONE_WRONG, 1),
    ("damage, sent again", damaged_again, ONE_FILLED, 2),
    ("a first sight", a_first_sight, ONE_FILLED, 1),
    ("a sight of no object", no_object, ONE_GONE, 1),
    ("a sight without an ETag", no_etag, ONE_WRONG, 1),
    ("an object changed", changed, ONE_CHANGED, 1),
    ("an object gone", gone, ONE_GONE, 1),
    ("an answer of another ETag", another_etag, ONE_CHANGED, 1),
    ("a stall raced", a_stall_raced, ONE_FILLED, 2),
    ("two stalls", two_stalls, ONE_LOST, 2),
    ("a reset, one attempt", a_reset_once, ONE_LOST, 1),
    ("a reset, sent again", a_reset_again, ONE_FILLED, 2),
    ("a short body, one attempt", short_once, ONE_LOST, 1),
    ("a short body, sent again", short_again, ONE_FILLED, 2),
    ("half the range", half_the_range, ONE_WRONG, 1),
    ("a whole object for a range", whole_for_a_range, ONE_LOST, 1),
    ("a 503, sent again", a_503_again, ONE_FILLED, 2),
    ("a 500, one attempt", a_500_once, ONE_REFUSED, 1),
    ("a deadline", a_deadline, ONE_LOST, 1),
    ("a burst through the room", a_burst, &FIVE_FILLED, 5),
    ("a turn after the version left", a_late_turn, LATE, 1),
    ("two origins", two_origins, &[(1, FILLED), (2, FILLED)], 2),
];

/// Two paths that are one run to the backend. A bit flipped in transit
/// changes the token, the result and the time of no completion, and the
/// trace hashes no byte of a body: only the origin's checksum tells the
/// two apart, and so the answers and the counts do.
const ONE_RUN: [&str; 2] = ["a whole object filled", "a whole object damaged"];

#[test]
fn every_path_replays_and_is_no_other_paths_run() {
    let mut runs: HashMap<u64, (&str, Run)> = HashMap::new();
    let mut twins = 0;
    for (name, run, answers, sent) in SCENARIOS {
        let (first, again) = (run(), run());
        assert_eq!(first, again, "{name}: a run replays");
        assert_eq!((&first.answers[..], first.sent), (answers, sent), "{name}");
        assert!(first.hash != 0 && first.took > 0, "{name}: {first:?}");
        let hash = first.hash;
        if let Some((other, was)) = runs.insert(hash, (name, first.clone())) {
            assert_eq!([other, name], ONE_RUN, "one run: {hash:#x}");
            assert_eq!((was.now, was.sent), (first.now, first.sent));
            assert!(was.answers != first.answers && was.counts != first.counts);
            twins += 1;
        }
    }
    assert_eq!((runs.len(), twins), (SCENARIOS.len() - 1, 1));
}
