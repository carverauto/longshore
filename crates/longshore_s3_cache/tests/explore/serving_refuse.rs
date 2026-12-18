// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Refusals revealing nothing, explored: a cache with its key table, and
//! three clients at once. One sends two requests signed with a secret
//! that is not the key's, one for object `obj`, which the cache holds,
//! one for `gone`, which is nowhere; one sends the same two signed by a
//! key that may read only under `tables/`; and one reads `obj` signed
//! well. Each starts at any step of the others, and every order of
//! completions, and a receive or a send cut short anywhere, are tried.
//!
//! Each refused request is answered the same 403, byte for byte, whether
//! its object is cached or not there; nothing of either is asked of the
//! origin or learned; and the request signed well is served whole.

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::rig::DENIED;
use crate::serving_drive::{Run, INVARIANTS};
use crate::serving_world::{Act, Plan, World, REGION};
use longshore_common::digest::Digester;
use longshore_common::io::Io;
use longshore_s3::sigv4::{authorization, Request, Scope, UNSIGNED_PAYLOAD};
use longshore_s3::time::amz_date;
use longshore_s3_cache::fill::FillSizes;
use longshore_sim::choose::{Asked, Chooser, Fault, LongshoreFaults};
use longshore_sim::Faults;

pub const NOTHING: &str =
    "a request refused for its signature or its prefix is answered the same whether its object is cached or not there, and nothing of it is asked of the origin";
const ALL: [&str; 7] = [
    INVARIANTS[0],
    INVARIANTS[1],
    INVARIANTS[2],
    INVARIANTS[3],
    INVARIANTS[4],
    INVARIANTS[5],
    NOTHING,
];

const CASES: [&str; 2] = [
    "a refusal sent while a body goes out from its chunk to another client",
    "a request head cut short by the network",
];
const BESIDE: u16 = 1 << 0;
const CUT: u16 = 1 << 1;

const ACTS: [Act; 3] = [Act::Start(0), Act::Start(1), Act::Start(2)];
const READER: (&str, &str) = ("AKIDREADER", "secret-of-the-reader/0123456789+abcdefghij");
const NARROW: (&str, &str) = ("AKIDNARROW", "secret-of-the-narrow-one/0123456789+abcd");
const FORGED: (&str, &str) = (READER.0, "not-the-secret-of-the-reader/0123456789+ab");
const FILE: &[u8] = b"AKIDREADER secret-of-the-reader/0123456789+abcdefghij 0:r:\n\
AKIDNARROW secret-of-the-narrow-one/0123456789+abcd 0:r:tables/\n";
const LEN: usize = 100;

/// The bytes of `obj`.
fn object() -> Vec<u8> {
    (0..LEN)
        .map(|at| (at as u8).wrapping_mul(7) ^ 0x3c)
        .collect()
}

/// A GET of `/bucket/{key}` signed by `(id, secret)` at `secs`.
fn signed(key: &str, (id, secret): (&str, &str), secs: u64) -> Vec<u8> {
    let date = amz_date(secs);
    let date_text = core::str::from_utf8(&date).expect("a date");
    let headers = [
        ("host", "cache.test"),
        ("x-amz-date", date_text),
        ("x-amz-content-sha256", UNSIGNED_PAYLOAD),
    ];
    let path = format!("/bucket/{key}");
    let req = Request::new("GET", &path, &[], &headers, UNSIGNED_PAYLOAD);
    let mut out = [0u8; 1024];
    let scope = Scope::new(id, secret, REGION, "s3", &date);
    let n = authorization(&req, &scope, &mut out).expect("signed");
    let auth = core::str::from_utf8(&out[..n]).expect("text");
    format!(
        "GET {path} HTTP/1.1\r\nHost: cache.test\r\nx-amz-date: {date_text}\r\n\
         x-amz-content-sha256: {UNSIGNED_PAYLOAD}\r\nAuthorization: {auth}\r\n\r\n"
    )
    .into_bytes()
}

/// What client `i` sends, signed at `secs`: two refused, or one read.
fn requests(i: usize, secs: u64) -> Vec<u8> {
    match i {
        0 => [signed("obj", FORGED, secs), signed("gone", FORGED, secs)].concat(),
        1 => [signed("obj", NARROW, secs), signed("gone", NARROW, secs)].concat(),
        _ => signed("obj", READER, secs),
    }
}

/// The 200 of `obj` at `etag`.
fn hit(etag: &str) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {LEN}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n"
    );
    [head.into_bytes(), object()].concat()
}

/// A chunk, and the key table.
fn plan(faults: Faults) -> Plan {
    Plan {
        peers: 3,
        chunks: 1,
        window: 1,
        fills: FillSizes::new(1, 4),
        object_most: 4096,
        objects: 1,
        keys: Some(FILE),
        faults,
        conns: 1,
        relays: 0,
        modes: None,
    }
}

/// The scenario: which faults may fire, how far to look, and which cases
/// must be reached.
#[derive(Clone, Copy)]
pub struct Refusing {
    bounds: Bounds,
    faults: Faults,
    cases: &'static [&'static str],
}

impl Refusing {
    /// Receives and sends cut short, within the bounds' faults.
    pub fn new(bounds: Bounds) -> Refusing {
        let on = 100_000;
        Refusing {
            bounds,
            faults: Faults::NONE.with_partial_recv(on).with_short_send(on),
            cases: &[],
        }
    }

    /// Require every case.
    pub fn all_cases(mut self) -> Refusing {
        self.cases = &CASES;
        self
    }
}

/// A run, what each client is to be given, and whether anything of a
/// refused request reached the origin.
pub struct Refused {
    run: Run,
    answers: [Vec<u8>; 3],
    told: bool,
    /// Decisions of the chooser looked at so far.
    asked_seen: usize,
}

impl Refused {
    /// Whether a receive was cut short in the decisions not looked at
    /// yet.
    fn cut(&mut self) -> bool {
        let script = self.run.world.io.sim.chooser().script().expect("scripted");
        let from = self.asked_seen;
        let decisions = script.asked()[from..].iter().zip(&script.given()[from..]);
        let cut = decisions
            .filter(|(_, answer)| **answer == 1)
            .any(|(d, _)| d.asked() == Asked::Fault(Fault::PARTIAL_RECV));
        self.asked_seen = script.asked().len();
        cut
    }

    /// What the step just taken reached, and whether what each client
    /// received is one of its answers so far.
    fn judge(&mut self, before: [u32; 2]) {
        let cut = self.cut();
        let w = &self.run.world;
        let refused_moved = (0..2).any(|i| w.peers[i].have > before[i]);
        let mut cases = if refused_moved && w.io.sends() > 0 {
            BESIDE
        } else {
            0
        };
        if cut {
            cases |= CUT;
        }
        // Nothing asked of the origin, nothing learned but what was put.
        self.told |= w.server.requests() != 0 || w.cache.store().paths() != 1;
        // A fault may break a connection only by cutting it short.
        for (i, answer) in self.answers.iter().enumerate() {
            self.run.judge(i, &[answer], false);
        }
        self.run.cases = cases;
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Refusing {}

impl Scenario for Refusing {
    type World = Refused;

    fn build(&self, chooser: Chooser) -> Refused {
        let mut world = World::new(&plan(self.faults), chooser);
        let etag = world.put("obj", &object());
        world.warm("obj", (&object(), &etag), &[0]);
        let refused = [DENIED.as_bytes(), DENIED.as_bytes()].concat();
        Refused {
            run: Run::new(world),
            answers: [refused.clone(), refused, hit(&etag)],
            told: false,
            asked_seen: 0,
        }
    }

    fn chooser<'r>(&self, r: &'r Refused) -> &'r Chooser {
        r.run.world.io.sim.chooser()
    }

    fn chooser_mut<'r>(&self, r: &'r mut Refused) -> &'r mut Chooser {
        r.run.world.io.sim.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &Refused, _: &Refused) -> Option<bool> {
        None
    }

    fn step(&self, r: &mut Refused) -> Stepped {
        let before = [r.run.world.peers[0].have, r.run.world.peers[1].have];
        let lens = [r.answers[0].len(), r.answers[1].len(), r.answers[2].len()];
        let start = |w: &mut World, i: usize| {
            let secs = w.io.unix_secs();
            w.start(i, &requests(i, secs), lens[i]);
        };
        let _: Option<Act> = r.run.step(&ACTS, start);
        r.judge(before);
        if r.run.ended {
            return Stepped::Ended;
        }
        if r.run.over(&ACTS) {
            r.run.left |= !r.run.world.let_go(&["obj"]);
            r.run.ended = true;
            return Stepped::Ended;
        }
        Stepped::Going
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, r: &Refused, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        r.run.digest(d);
        d.add(&r.told);
        into.add(&d.digest());
    }

    fn seen(&self, r: &Refused) -> Seen {
        r.run.seen(&[r.told], self.cases, &CASES)
    }

    fn invariants(&self) -> &'static [&'static str] {
        &ALL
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

    /// Within `faults` cut receives and sends and `orders` departures
    /// from the first order of completions; what the backend chooses on
    /// its own takes its usual course.
    fn refusing(faults: u32, orders: u32) -> Refusing {
        let bounds = Bounds::new()
            .usual(Kind::Odds)
            .usual(Kind::Wait)
            .faults(faults)
            .orders(orders)
            .depth(300)
            .timeout(crate::limit(600))
            .states(200_000_000);
        Refusing::new(bounds)
    }

    #[test]
    fn a_run_answering_zeros_settles_every_client_in_under_forty_steps() {
        let (asked, seen) = measure(&refusing(0, 0));
        assert!(asked.len() < 40 && seen.is_settled(), "{asked:?} {seen:?}");
        assert_eq!(seen.broken_bits(), 0, "{seen:?}");
    }

    #[test]
    fn a_list_of_answers_that_breaks_nothing_of_the_refusals_replays_clean() {
        assert!(replay(&refusing(1, 1), &[]).broken().is_empty());
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "an exploration: run in release by scripts/test-explore.sh"
    )]
    fn refusals_reveal_nothing_in_any_order_with_a_cut_anywhere_and_reach_their_cases() {
        let report = covered(&refusing(1, 1).all_cases());
        assert!(report.states() > 1_000, "{report}");
    }
}
