// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The scenario: the world, the driver's step, the digest, and what is
//! seen at each quiet point.

use crate::explore::{self, Bounds, KeptInArena, Scenario, Seen, Stepped};
use crate::peer::End;
use crate::rig::{denied_closing, Rig, ETAG, GET_CLOSE};
use longshore_common::digest::{Digest, Digester};
use longshore_common::io::BufId;
use longshore_sim::choose::{Asked, Chooser, Fault, LongshoreFaults};
use longshore_sim::Faults;

pub const ONCE: &str =
    "every request ends exactly once, with the cache's whole answer unless a fault broke its connection";
pub const BOOKS: &str = "the cache's books agree at every quiet point";
pub const OWNED: &str = "every completion has an owner";
pub const MOVING: &str = "the simulator is never stuck before the run has settled";
const INVARIANTS: [&str; 4] = [ONCE, BOOKS, OWNED, MOVING];

const CASES: [&str; 4] = [
    "a send taken short while the cache owes an answer",
    "a receive cut short",
    "a connection reset",
    "a connect refused",
];

const CLIENTS: u32 = 2;
/// More than the cache sends before it closes: the second client reads
/// until the cache finishes the connection.
const UNTIL_CLOSED: usize = 4_000;

/// The cache and its clients, which faults may fire, which cases must be
/// reached, and how far to look.
#[derive(Clone, Copy)]
pub struct Serving {
    bounds: Bounds,
    faults: Faults,
    cases: &'static [&'static str],
}

impl Serving {
    /// Every kind of fault, and no case required.
    pub fn new(bounds: Bounds) -> Serving {
        let on = 100_000;
        Serving {
            bounds,
            faults: Faults::NONE
                .with_connect_refused(on)
                .with_reset(on)
                .with_short_send(on)
                .with_partial_recv(on)
                .with_delay(on),
            cases: &[],
        }
    }

    /// Only these faults.
    pub fn faults(mut self, faults: Faults) -> Serving {
        self.faults = faults;
        self
    }

    /// Require every case.
    pub fn all_cases(mut self) -> Serving {
        self.cases = &CASES;
        self
    }
}

/// One run: the rig, and the driver's books.
pub struct World {
    rig: Rig,
    /// The simulator could go no further.
    stuck: bool,
    /// A fault that breaks a connection has fired.
    broke: bool,
    /// Decisions of the chooser looked at so far.
    asked_seen: usize,
    /// The cases the last step reached.
    cases: u8,
}

/// The object the cache holds, whose body is sent from its chunk.
const KEY: &str = "key";
const BODY: &[u8] = b"the bytes of an object the cache holds, sent from its chunk";
/// A read of it, kept alive.
const HIT: &[u8] = b"GET /bucket/key HTTP/1.1\r\nHost: cache.test\r\n\r\n";

/// The answer to [`HIT`].
fn hit() -> String {
    let body = core::str::from_utf8(BODY).expect("text");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: {ETAG}\r\n\r\n{body}",
        BODY.len()
    )
}

/// What each client should read: the first, two answers with a body on
/// a connection kept open; the second, a refusal and the end of its
/// connection.
fn expected(client: usize) -> String {
    match client {
        0 => hit().repeat(2),
        _ => denied_closing(),
    }
}

impl World {
    fn new(chooser: Chooser, faults: Faults) -> World {
        let mut rig = Rig::chosen(chooser, faults, CLIENTS, 2);
        rig.warm(KEY, BODY);
        rig.start(0, &[HIT, HIT].concat(), 2 * hit().len());
        rig.start(1, GET_CLOSE, UNTIL_CLOSED);
        World {
            rig,
            stuck: false,
            broke: false,
            asked_seen: 0,
            cases: 0,
        }
    }

    fn settled(&self) -> bool {
        self.rig.settled() && self.rig.cache.open() == 0
    }

    /// The faults that fired in the decisions not looked at yet.
    fn fired(&mut self) -> [bool; 4] {
        let script = self.rig.io.chooser().script().expect("scripted");
        let mut fired = [false; 4];
        let from = self.asked_seen;
        for (d, &answer) in script.asked()[from..].iter().zip(&script.given()[from..]) {
            if let (Asked::Fault(f), 1) = (d.asked(), answer) {
                match f {
                    Fault::SHORT_SEND => fired[0] = true,
                    Fault::PARTIAL_RECV => fired[1] = true,
                    Fault::RESET => fired[2] = true,
                    Fault::CONNECT_REFUSED => fired[3] = true,
                    _ => {}
                }
            }
        }
        self.asked_seen = script.asked().len();
        fired
    }

    /// Whether client `i` has read what it should have, so far and at its
    /// end.
    fn read_well(&self, i: usize) -> bool {
        let want = expected(i);
        let peer = &self.rig.peers[i];
        let got = &self.rig.io.peek(peer.rx)[..peer.have as usize];
        if !want.as_bytes().starts_with(got) {
            return false;
        }
        let whole = got.len() == want.len();
        match (i, self.rig.peers[i].end) {
            (_, None) => true,
            (0, Some(End::Whole)) | (1, Some(End::Finished)) => whole || self.broke,
            (_, Some(End::Whole | End::Finished | End::Failed(_))) => self.broke,
        }
    }
}

// SAFETY: the world is built and stepped on its thread alone, holds what
// it allocates and static data, and nothing outside it keeps a pointer
// into it; `chooser`, `digest`, `same` and `seen` change nothing.
unsafe impl KeptInArena for Serving {}

impl Scenario for Serving {
    type World = World;

    fn build(&self, chooser: Chooser) -> World {
        World::new(chooser, self.faults)
    }

    fn chooser<'r>(&self, run: &'r World) -> &'r Chooser {
        run.rig.io.chooser()
    }

    fn chooser_mut<'r>(&self, run: &'r mut World) -> &'r mut Chooser {
        run.rig.io.chooser_mut()
    }

    /// Longshore's objects have no equality: two worlds that reach one
    /// digest are compared by what they do next.
    fn same(&self, _: &World, _: &World) -> Option<bool> {
        None
    }

    fn step(&self, run: &mut World) -> Stepped {
        let owed = !run.rig.cache.at_rest();
        if !run.rig.step() {
            run.stuck = true;
            return Stepped::Ended;
        }
        let fired = run.fired();
        run.broke |= fired[2] || fired[3];
        run.cases = u8::from(fired[0] && owed)
            | u8::from(fired[1]) << 1
            | u8::from(fired[2]) << 2
            | u8::from(fired[3]) << 3;
        if run.settled() {
            Stepped::Ended
        } else {
            Stepped::Going
        }
    }

    /// Longshore's digest of the world, folded into the explorer's.
    fn digest(&self, run: &World, into: &mut explore::Digester) {
        let d = &mut Digester::new();
        let mut dead: Vec<BufId> = run.rig.cache.dead_buffers().collect();
        dead.extend(run.rig.peers.iter().filter_map(|p| p.dead_buffer()));
        run.rig.io.digest_except(&dead, d);
        run.rig.cache.digest(d);
        // Of the cache's buffers, only the bytes it will read again.
        for (buf, from, to) in run.rig.cache.live_spans() {
            d.add(&(buf, from, to));
            d.add_contents(&run.rig.io.peek(buf)[from as usize..to as usize]);
        }
        d.add(&run.rig.peers);
        d.add(&run.rig.unowned);
        d.add(&run.rig.broken);
        d.add(&run.stuck);
        d.add(&run.broke);
        into.add(&d.digest());
    }

    fn seen(&self, run: &World) -> Seen {
        let mut seen = Seen::new().settled(run.settled());
        if !(run.read_well(0) && run.read_well(1)) {
            seen = seen.broken(0);
        }
        if run.rig.broken.is_some() {
            seen = seen.broken(1);
        }
        if run.rig.unowned != 0 {
            seen = seen.broken(2);
        }
        if run.stuck {
            seen = seen.broken(3);
        }
        for (local, name) in self.cases.iter().enumerate() {
            let case = CASES.iter().position(|c| c == name).expect("a case");
            if run.cases & (1 << case) != 0 {
                seen = seen.reached(local);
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
