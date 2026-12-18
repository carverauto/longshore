// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The store, the in-tree server and a credentials file on one simulated
//! `Io`. A run makes a few calls, each drawn from the exploration's
//! palette: an operation on one of two keys (store, fetch, erase), letting
//! time pass until an operation ends, or an operator's move (the
//! credentials file rewritten with a new key; that key allowed at the
//! server; the old one is never revoked). With each operation the server's
//! answer to the next request is drawn: as it should be, or, at most so
//! often, slow down, a server error, the connection closed, or a fetched
//! body with one bit flipped. Every store sends its CRC-64/NVME and the
//! server keeps it.
//!
//! The properties, judged after every call: every operation ends exactly
//! once; one reported stored is what the server holds; bytes reported
//! fetched are the server's and were checked against its checksum (a body
//! with a wrong checksum is never accepted); no operation takes more attempts than
//! allowed; no caller's request is refused for its signature (the store
//! signs with a new key only once the server has accepted it). At the end
//! every operation has ended.

use crate::creds_world::{file, KEY_A, KEY_B, MS, TX};
use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::setup::{store, turn};
use longshore_common::digest::Digest;
use longshore_common::digest::Digester;
use longshore_common::io::{BufId, Completions, FileId, Io};
use longshore_http_client::server::{Behavior, Server};
use longshore_s3::s3::{Checksum, Done, Outcome, S3};
use longshore_sim::choose::{Chooser, Kind};
use longshore_sim::{Faults, SimIo};

pub const HOLDS: &str = "the store keeps its promises at every call and at the end";
const INVARIANTS: [&str; 1] = [HOLDS];

pub const STORED: &str = "an object was stored";
pub const RETRIED: &str = "an operation was retried";
pub const ROTATED: &str = "the store moved to the new key";
pub const FAILED: &str = "an operation failed";
pub const FLIPPED: &str = "a fetched body failed its checksum";
const CASES: [&str; 5] = [STORED, RETRIED, ROTATED, FAILED, FLIPPED];

const RX: BufId = BufId::new(10);
const LEN: u32 = 100;
const KEYS: [&str; 2] = ["a", "b"];
/// What the network does wrong: connections reset, short sends, partial
/// receives.
const NETWORK: Faults = Faults::NONE
    .with_reset(20_000)
    .with_short_send(200_000)
    .with_partial_recv(200_000);

/// A call of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    Store,
    Fetch,
    Erase,
    /// Let time pass until an operation ends, or a while.
    Settle,
    /// The operator rewrites the credentials file with the new key.
    Rotate,
    /// The operator allows the new key at the server.
    Allow,
}

/// Operations and time.
pub const OPERATIONS: [Call; 4] = [Call::Store, Call::Fetch, Call::Erase, Call::Settle];
/// The same, with the operator moving to a new key.
pub const ROTATION: [Call; 4] = [Call::Store, Call::Settle, Call::Rotate, Call::Allow];

/// The server's answers to draw from: the first as it should be.
const ANSWERS: [Behavior; 5] = [
    Behavior::Normal,
    Behavior::Status(503),
    Behavior::Status(500),
    Behavior::CloseBeforeResponse,
    Behavior::FlipBit(10),
];

/// An exploration of `calls` calls drawn from `palette`, with at most
/// `ops_max` operations and `bad_max` answers that are not as they should
/// be, within `bounds`.
#[derive(Clone)]
pub struct Stores {
    bounds: Bounds,
    palette: &'static [Call],
    calls: usize,
    ops_max: usize,
    bad_max: u32,
    attempts_max: u32,
    cases: &'static [&'static str],
}

impl Stores {
    pub fn new(palette: &'static [Call], calls: usize, bounds: Bounds) -> Stores {
        Stores {
            bounds: bounds.depth(calls as u32 + 2),
            palette,
            calls,
            ops_max: 2,
            bad_max: 1,
            // The store's limit: two, so that one answer not as it should
            // be and one fault use it up.
            attempts_max: 2,
            cases: &[],
        }
    }

    /// At most `n` operations in a run.
    pub fn ops_max(mut self, n: usize) -> Stores {
        self.ops_max = n;
        self
    }

    /// At most `n` of the server's answers not as they should be.
    pub fn bad_max(mut self, n: u32) -> Stores {
        self.bad_max = n;
        self
    }

    /// Require these cases to be reached.
    pub fn cases(mut self, cases: &'static [&'static str]) -> Stores {
        self.cases = cases;
        self
    }
}

/// An operation submitted: its call and key, and whether it is a fetch
/// that drew a flipped body.
#[derive(Clone, Copy, Debug, Hash)]
struct Submitted {
    call: Call,
    key: usize,
    flipped: bool,
}

/// One run, and how it went.
pub struct World {
    io: SimIo,
    s3: S3,
    server: Server,
    out: Completions,
    creds: FileId,
    submitted: Vec<Submitted>,
    done: Vec<Done>,
    bad: u32,
    attempts_max: u32,
    rotated: bool,
    allowed: bool,
    calls: usize,
    broken: Option<String>,
    ended: bool,
}

impl World {
    /// What broke, if anything did.
    pub fn broken(&self) -> Option<&str> {
        self.broken.as_deref()
    }

    fn new(chooser: Chooser, attempts_max: u32) -> World {
        let (mut io, s3, server, creds) = store(chooser, attempts_max, true);
        for (i, b) in io.buf(TX)[..LEN as usize].iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(29) ^ 0x5a;
        }
        World {
            io,
            s3,
            server,
            out: Completions::new(16),
            creds,
            submitted: Vec::new(),
            done: Vec::new(),
            bad: 0,
            attempts_max,
            rotated: false,
            allowed: false,
            calls: 0,
            broken: None,
            ended: false,
        }
    }

    /// One tick of the backend, its completions routed, and what ended
    /// judged.
    fn tick(&mut self) -> Result<(), String> {
        turn(&mut self.io, &mut self.s3, &mut self.server, &mut self.out)?;
        while let Some(d) = self.s3.poll() {
            self.ended(&d)?;
            self.done.push(d);
        }
        Ok(())
    }
}

/// The next call, drawn from `palette` among those still open.
fn draw(w: &mut World, s: &Stores) -> Call {
    let ops = w.submitted.len();
    let mut open = [Call::Settle; 6];
    let mut n = 0;
    for &c in s.palette {
        let left = match c {
            Call::Store | Call::Fetch | Call::Erase => ops < s.ops_max,
            Call::Rotate => !w.rotated,
            Call::Allow => !w.allowed,
            Call::Settle => true,
        };
        if left {
            open[n] = c;
            n += 1;
        }
    }
    open[w.io.chooser_mut().below(Kind::Act, n as u64) as usize]
}

/// Make `call`; an operation draws the server's answer to the next
/// request with it.
fn call(w: &mut World, s: &Stores, call: Call) -> Result<(), String> {
    match call {
        Call::Store | Call::Fetch | Call::Erase => {
            let key = w.io.chooser_mut().below(Kind::Act, 2) as usize;
            let bad_left = w.bad < s.bad_max;
            let answers = if bad_left { ANSWERS.len() } else { 1 };
            let answer = w.io.chooser_mut().below(Kind::Act, answers as u64) as usize;
            if answer != 0 {
                w.bad += 1;
                w.server.script(ANSWERS[answer]);
            }
            let token = w.submitted.len() as u64;
            let k = KEYS[key];
            let submitted = match call {
                Call::Store => w.s3.store(&mut w.io, token, k, TX, LEN, Checksum::Compute),
                Call::Fetch => w.s3.fetch(&mut w.io, token, k, None, RX),
                Call::Erase | Call::Settle | Call::Rotate | Call::Allow => {
                    w.s3.erase(&mut w.io, token, k)
                }
            };
            submitted.map_err(|e| format!("{call:?} refused: {e:?}"))?;
            let flipped = call == Call::Fetch && matches!(ANSWERS[answer], Behavior::FlipBit(_));
            w.submitted.push(Submitted { call, key, flipped });
            Ok(())
        }
        Call::Settle => {
            let (ended, until) = (w.done.len(), w.io.now_ns() + 300 * MS);
            while w.done.len() == ended && w.io.now_ns() < until {
                w.tick()?;
            }
            Ok(())
        }
        Call::Rotate => {
            w.rotated = true;
            let creds = w.creds;
            w.io.set_file(creds, Some(file(KEY_B).as_bytes()));
            Ok(())
        }
        Call::Allow => {
            w.allowed = true;
            w.server.allow_access_keys(&[KEY_A, KEY_B]);
            Ok(())
        }
    }
}

/// The end of a run: time until every operation has ended.
fn finish(w: &mut World) -> Result<(), String> {
    let until = w.io.now_ns() + 5_000 * MS;
    while w.done.len() < w.submitted.len() && w.io.now_ns() < until {
        w.tick()?;
    }
    if w.done.len() < w.submitted.len() {
        return Err(format!(
            "{} of {} operations never ended",
            w.submitted.len() - w.done.len(),
            w.submitted.len()
        ));
    }
    Ok(())
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Stores {}

impl Scenario for Stores {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        let mut w = World::new(chooser, self.attempts_max);
        // On once the world is up: what the network does wrong, at most as
        // often as the bounds allow.
        w.io.set_faults(NETWORK);
        w
    }

    fn chooser<'r>(&self, w: &'r World) -> &'r Chooser {
        w.io.chooser()
    }

    fn chooser_mut<'r>(&self, w: &'r mut World) -> &'r mut Chooser {
        w.io.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &World, _: &World) -> Option<bool> {
        None
    }

    fn step(&self, w: &mut World) -> Stepped {
        let last = w.calls == self.calls;
        let outcome = if last {
            finish(w)
        } else {
            let c = draw(w, self);
            call(w, self, c)
        };
        w.calls += 1;
        match outcome {
            Ok(()) if last => {
                w.ended = true;
                Stepped::Ended
            }
            Ok(()) => Stepped::Going,
            Err(why) => {
                w.broken = Some(why);
                Stepped::Ended
            }
        }
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, w: &World, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        let World {
            io,
            s3,
            server,
            out,
            // Fixed when the world is built.
            creds: _,
            submitted,
            done,
            bad,
            // Fixed when the world is built.
            attempts_max: _,
            rotated,
            allowed,
            calls,
            broken,
            ended,
        } = w;
        io.digest_except(&[], d);
        s3.digest(d);
        server.digest(d);
        out.digest(d);
        d.add(submitted);
        d.add(done);
        d.add(&(bad, rotated, allowed, calls, broken.is_some(), ended));
        into.add(&d.digest());
    }

    fn seen(&self, w: &World) -> Seen {
        let mut seen = Seen::new().settled(w.ended);
        if w.broken.is_some() {
            seen = seen.broken(0);
        }
        let reached = [
            w.done.iter().any(|d| d.outcome() == Outcome::Stored),
            w.done.iter().any(|d| d.attempts() > 1),
            w.s3.access_key() == KEY_B,
            w.done
                .iter()
                .any(|d| matches!(d.outcome(), Outcome::Fatal(_))),
            w.refused_a_flipped_body(),
        ];
        for (i, name) in CASES.iter().enumerate() {
            if let (true, Some(at)) = (reached[i], self.cases.iter().position(|c| c == name)) {
                seen = seen.reached(at);
            }
        }
        seen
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

#[path = "ended.rs"]
mod ended;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
