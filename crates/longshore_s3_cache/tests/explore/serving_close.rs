// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A client closing mid-response, explored. Object `o` is a block and a
//! hundred bytes; its first block is in memory, its second only at the
//! origin. One client reads a range across both blocks, its body two
//! pieces through a window of two: the first sent from its chunk at once,
//! the second fetched; and hangs up at any step: before its request is
//! read, while it waits on the origin, before its answer reaches it, in
//! its body, with a zero-copy send of it in flight. Another client reads a range of
//! the second block alone, and so waits on the same fetch, at any step
//! of the first. Every order of completions within the bounds is tried.
//!
//! The cache lets go of every hold, the fetch goes on for whoever still
//! waits, the slot is freed, and the other client is answered whole.

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::peer::At;
use crate::serving_drive::{Run, INVARIANTS};
use crate::serving_world::{Act, Plan, World, BLOCK};
use longshore_common::digest::Digester;
use longshore_s3_cache::fill::FillSizes;
use longshore_sim::choose::Chooser;
use longshore_sim::Faults;

const CASES: [&str; 4] = [
    "a client gone while its request waited on the origin",
    "a client gone before any of its answer reached it, nothing fetched for it",
    "a client gone in the middle of its answer's body",
    "a client gone while a zero-copy send to it was in flight",
];
const WAITING: u16 = 1 << 0;
const UNANSWERED: u16 = 1 << 1;
const IN_BODY: u16 = 1 << 2;
const SENDING: u16 = 1 << 3;

/// The first client starts; the second, and the first's hang-up, come
/// in either order at any step after.
const ACTS: [Act; 3] = [Act::Start(0), Act::Start(1), Act::HangUp(0)];
const KEY: &str = "o";
const SIZE: usize = BLOCK as usize + 100;
/// The ranges the clients read: across both blocks, and of the second.
const RANGES: [(usize, usize); 2] = [(SIZE - 136, SIZE - 37), (SIZE - 100, SIZE - 91)];
/// More than any answer: each client reads until the cache closes.
const UNTIL_CLOSED: usize = 4_000;

/// The bytes of the object.
fn object() -> Vec<u8> {
    (0..SIZE)
        .map(|at| (at as u8).wrapping_mul(29) ^ 0xa5)
        .collect()
}

/// Client `i`'s read of its range, closing behind its answer.
fn request(i: usize) -> Vec<u8> {
    let (first, last) = RANGES[i];
    format!(
        "GET /bucket/{KEY} HTTP/1.1\r\nHost: cache.test\r\nRange: bytes={first}-{last}\r\n\
         Connection: close\r\n\r\n"
    )
    .into_bytes()
}

/// The head of client `i`'s answer at `etag`, and its body.
fn answer(i: usize, etag: &str) -> (Vec<u8>, Vec<u8>) {
    let (first, last) = RANGES[i];
    let len = last - first + 1;
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\n\
         Content-Range: bytes {first}-{last}/{SIZE}\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\nConnection: close\r\n\r\n"
    );
    (head.into_bytes(), object()[first..=last].to_vec())
}

/// A chunk for each block, a window of two, one fetch at a time.
fn plan() -> Plan {
    Plan {
        peers: 2,
        chunks: 2,
        window: 2,
        fills: FillSizes::new(1, 4),
        object_most: SIZE as u32,
        objects: 1,
        keys: None,
        faults: Faults::NONE,
        conns: 1,
        relays: 0,
        modes: None,
    }
}

/// The scenario: how far to look, and which cases must be reached.
#[derive(Clone, Copy)]
pub struct Closing {
    bounds: Bounds,
    cases: &'static [&'static str],
}

impl Closing {
    pub fn new(bounds: Bounds) -> Closing {
        Closing { bounds, cases: &[] }
    }

    /// Require every case.
    pub fn all_cases(mut self) -> Closing {
        self.cases = &CASES;
        self
    }
}

/// A run, the answer each client is to be given, and how long the first
/// one's head is.
pub struct Closed {
    run: Run,
    answers: [Vec<u8>; 2],
    head: usize,
}

impl Closed {
    /// Where the first client was when it hung up: `was` where it stood.
    fn gone(&mut self, was: At) {
        let w = &self.run.world;
        let have = w.peers[0].have as usize;
        let other_idle = w.peers[1].at == At::Idle || w.peers[1].done();
        let mut cases = 0;
        if have == 0 && w.cache.fills().in_flight() > 0 {
            cases |= WAITING;
        }
        if have == 0 && w.cache.fills().in_flight() == 0 && was == At::Receiving {
            cases |= UNANSWERED;
        }
        if have >= self.head && have < self.answers[0].len() {
            cases |= IN_BODY;
        }
        if w.io.sends() > 0 && other_idle {
            cases |= SENDING;
        }
        self.run.cases = cases;
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Closing {}

impl Scenario for Closing {
    type World = Closed;

    fn build(&self, chooser: Chooser) -> Closed {
        let mut world = World::new(&plan(), chooser);
        let bytes = object();
        let etag = world.put(KEY, &bytes);
        world.warm(KEY, (&bytes, &etag), &[0]);
        let ((head, first), (second_head, second)) = (answer(0, &etag), answer(1, &etag));
        Closed {
            run: Run::new(world),
            head: head.len(),
            answers: [[head, first].concat(), [second_head, second].concat()],
        }
    }

    fn chooser<'r>(&self, c: &'r Closed) -> &'r Chooser {
        c.run.world.io.sim.chooser()
    }

    fn chooser_mut<'r>(&self, c: &'r mut Closed) -> &'r mut Chooser {
        c.run.world.io.sim.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &Closed, _: &Closed) -> Option<bool> {
        None
    }

    fn step(&self, c: &mut Closed) -> Stepped {
        let start = |w: &mut World, i: usize| w.start(i, &request(i), UNTIL_CLOSED);
        let was = c.run.world.peers[0].at;
        if c.run.step(&ACTS, start) == Some(Act::HangUp(0)) {
            c.gone(was);
        }
        for (i, answer) in c.answers.iter().enumerate() {
            c.run.judge(i, &[answer], false);
        }
        if c.run.ended {
            return Stepped::Ended;
        }
        if c.run.over(&ACTS) {
            c.run.left |= !c.run.world.let_go(&[KEY]);
            c.run.ended = true;
            return Stepped::Ended;
        }
        Stepped::Going
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, c: &Closed, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        c.run.digest(d);
        into.add(&d.digest());
    }

    fn seen(&self, c: &Closed) -> Seen {
        c.run.seen(&[], self.cases, &CASES)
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
    use crate::explore::replay;
    use crate::serving_drive::measure;
    use longshore_sim::choose::Kind;

    /// What the backend chooses on its own takes its usual course.
    fn closing(orders: u32) -> Closing {
        let bounds = Bounds::new()
            .usual(Kind::Odds)
            .usual(Kind::Wait)
            .faults(0)
            .orders(orders)
            .depth(300)
            .timeout(crate::limit(600))
            .states(200_000_000);
        Closing::new(bounds)
    }

    #[test]
    fn a_run_answering_zeros_settles_both_clients_in_under_forty_steps() {
        let (asked, seen) = measure(&closing(0));
        assert!(asked.len() < 40 && seen.is_settled(), "{asked:?} {seen:?}");
        assert_eq!(seen.broken_bits(), 0, "{seen:?}");
    }

    #[test]
    fn a_list_of_answers_that_breaks_nothing_of_a_hang_up_replays_clean() {
        assert!(replay(&closing(1), &[]).broken().is_empty());
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "an exploration: run in release by scripts/test-explore.sh"
    )]
    fn a_client_hanging_up_anywhere_in_its_answer_reaches_its_cases() {
        let report = covered(&closing(1).all_cases());
        assert!(report.states() > 1_000, "{report}");
    }
}
