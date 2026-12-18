// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Eviction against a send in flight, explored: a cache of one memory
//! chunk, which holds the one block of object `a`. One client reads `a`,
//! from the chunk, with a zero-copy send; another reads `b`, which only
//! the origin has, so that its fetch needs the chunk and the policy
//! evicts `a`. Either may come first, and the second at any step of the
//! first; every order of completions within the bounds, and how long the
//! backend reads a zero-copy send's buffer, are tried.
//!
//! The chunk is refilled only once the send of `a` has let go of it, so
//! that send carries `a`'s bytes, never `b`'s; a fetch that finds no
//! chunk free waits for one, under the answer's bound, past which it
//! would be answered 503, which S3 clients retry.

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::serving_drive::{Run, INVARIANTS};
use crate::serving_world::{Act, Plan, World};
use longshore_common::digest::Digester;
use longshore_s3_cache::fill::FillSizes;
use longshore_sim::choose::Chooser;
use longshore_sim::Faults;

const CASES: [&str; 3] = [
    "a block evicted while a send of it is in flight",
    "a fetch that waited for the chunk a send holds",
    "the chunk refilled with the other block once its send let go",
];
const EVICTED: u16 = 1 << 0;
const WAITED: u16 = 1 << 1;
const REFILLED: u16 = 1 << 2;

const ACTS: [Act; 2] = [Act::Start(0), Act::Start(1)];
const KEYS: [&str; 2] = ["a", "b"];
const LEN: usize = 100;
const BUSY: &str = "HTTP/1.1 503 Service Unavailable\r\n\
Content-Type: application/xml\r\n\
Content-Length: 126\r\n\
Retry-After: 1\r\n\
\r\n\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<Error><Code>SlowDown</Code><Message>Please reduce your request rate.</Message></Error>";

/// The bytes of object `k`.
fn object(k: usize) -> Vec<u8> {
    (0..LEN)
        .map(|at| (at as u8 ^ 0x5a).wrapping_add(k as u8 * 101))
        .collect()
}

/// A read of object `k`, its connection kept: the cache reads on behind
/// the answer while the backend still reads the chunk, and the client
/// hangs up once it has an answer's worth of bytes.
fn request(k: usize) -> Vec<u8> {
    let key = KEYS[k];
    format!("GET /bucket/{key} HTTP/1.1\r\nHost: cache.test\r\n\r\n").into_bytes()
}

/// The 200 of object `k` at `etag`.
fn hit(k: usize, etag: &str) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {LEN}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n"
    );
    [head.into_bytes(), object(k)].concat()
}

/// One chunk, a window of one, one fetch at a time with room for one
/// more to wait.
fn plan() -> Plan {
    Plan {
        peers: 2,
        chunks: 1,
        window: 1,
        fills: FillSizes::new(1, 4).with_room(1),
        object_most: 4096,
        objects: 2,
        keys: None,
        faults: Faults::NONE,
        conns: 1,
        relays: 0,
        modes: None,
    }
}

/// The scenario: how far to look, and which cases must be reached.
#[derive(Clone, Copy)]
pub struct Evicting {
    bounds: Bounds,
    cases: &'static [&'static str],
}

impl Evicting {
    pub fn new(bounds: Bounds) -> Evicting {
        Evicting { bounds, cases: &[] }
    }

    /// Require every case.
    pub fn all_cases(mut self) -> Evicting {
        self.cases = &CASES;
        self
    }
}

/// A run, and the answers each client may be given, of which it reads
/// as many bytes as a 200 has.
pub struct Evicted {
    run: Run,
    answers: [[Vec<u8>; 2]; 2],
}

impl Evicted {
    /// What the step just taken reached, and whether each client was
    /// answered well so far.
    fn judge(&mut self) {
        let w = &self.run.world;
        let sent_from_none = w.io.sends() > 0 && w.cache.store().memory_blocks() == 0;
        let mut cases = if sent_from_none { EVICTED } else { 0 };
        // The read of `b` evicted `a`, found its chunk still held by the
        // send, and waits, nothing fetched and nothing answered yet.
        let held = w.cache.store().memory_blocks() == 0 && w.cache.extents().free_count() == 0;
        if held && w.cache.fills().at_rest() && w.received(1).is_empty() {
            cases |= WAITED;
        }
        for (i, answers) in self.answers.iter().enumerate() {
            let answers: [&[u8]; 2] = [&answers[0], &answers[1]];
            self.run.judge(i, &answers, false);
        }
        self.run.cases = cases;
    }

    /// At the end: both clients read their object, so the one chunk was
    /// refilled; and every chunk is free once the store forgets both.
    fn end(&mut self) {
        let w = &self.run.world;
        if (0..2).all(|i| w.received(i) == &self.answers[i][0][..]) {
            self.run.cases |= REFILLED;
        }
        self.run.left |= !self.run.world.let_go(&KEYS);
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Evicting {}

impl Scenario for Evicting {
    type World = Evicted;

    fn build(&self, chooser: Chooser) -> Evicted {
        let mut world = World::new(&plan(), chooser);
        let etags = [0, 1].map(|k| world.put(KEYS[k], &object(k)));
        world.warm(KEYS[0], (&object(0), &etags[0]), &[0]);
        let answers = [0, 1].map(|k| [hit(k, &etags[k]), BUSY.as_bytes().to_vec()]);
        Evicted {
            run: Run::new(world),
            answers,
        }
    }

    fn chooser<'r>(&self, run: &'r Evicted) -> &'r Chooser {
        run.run.world.io.sim.chooser()
    }

    fn chooser_mut<'r>(&self, run: &'r mut Evicted) -> &'r mut Chooser {
        run.run.world.io.sim.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &Evicted, _: &Evicted) -> Option<bool> {
        None
    }

    fn step(&self, e: &mut Evicted) -> Stepped {
        let expect = e.answers[0][0].len();
        let start = |w: &mut World, i: usize| w.start(i, &request(i), expect);
        let _: Option<Act> = e.run.step(&ACTS, start);
        e.judge();
        if e.run.ended {
            return Stepped::Ended;
        }
        if e.run.over(&ACTS) {
            e.end();
            e.run.ended = true;
            return Stepped::Ended;
        }
        Stepped::Going
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, e: &Evicted, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        e.run.digest(d);
        into.add(&d.digest());
    }

    fn seen(&self, e: &Evicted) -> Seen {
        e.run.seen(&[], self.cases, &CASES)
    }

    fn invariants(&self) -> &'static [&'static str] {
        &INVARIANTS
    }

    fn cases(&self) -> &'static [&'static str] {
        self.cases
    }

    fn bounds(&self) -> Bounds {
        self.bounds
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::covered;
    use crate::explore::{explore, replay, ExploreError};
    use crate::serving_drive::{measure, BYTES};
    use longshore_sim::choose::Kind;

    /// How long the backend keeps a zero-copy send's buffer is the
    /// chooser's: at once, or one to six steps, its least, middle and
    /// most tried. Whether it lets go at once is left at its usual
    /// course, which is not to.
    fn evicting(orders: u32) -> Evicting {
        let bounds = Bounds::new()
            .usual(Kind::Odds)
            .faults(0)
            .orders(orders)
            .depth(300)
            .timeout(crate::limit(600))
            .states(200_000_000);
        Evicting::new(bounds)
    }

    #[test]
    fn a_run_answering_zeros_settles_both_clients_in_under_forty_steps() {
        let (asked, seen) = measure(&evicting(0));
        assert!(asked.len() < 40 && seen.is_settled(), "{asked:?} {seen:?}");
        assert_eq!(seen.broken_bits(), 0, "{seen:?}");
    }

    #[test]
    fn a_list_of_answers_that_breaks_nothing_of_eviction_replays_clean() {
        assert!(replay(&evicting(1), &[]).broken().is_empty());
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "an exploration: run in release by scripts/test-explore.sh"
    )]
    fn eviction_against_a_send_in_flight_reaches_its_cases() {
        let report = covered(&evicting(2).all_cases());
        assert!(report.states() > 1_000, "{report}");
    }

    #[test]
    #[cfg_attr(
        not(longshore_mutant = "cache_hold_released_early"),
        ignore = "needs --cfg longshore_mutant=\"cache_hold_released_early\""
    )]
    fn a_chunk_let_go_at_a_sends_first_completion_is_found() {
        // The fetch of the other block lands in the chunk while the send
        // still reads it.
        let scenario = evicting(1);
        let failure = explore(&scenario).unwrap_err();
        let ExploreError::Broken { property, answers } = &failure else {
            panic!("{failure}");
        };
        assert_eq!(*property, BYTES, "{failure}");
        assert!(replay(&scenario, answers).broken().contains(&BYTES));
    }
}
