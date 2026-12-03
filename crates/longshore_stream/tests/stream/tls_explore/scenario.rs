// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The exploration of a TLS stream pair (`world`): each step one tick of
//! the simulator, the faults within the bounds the explorer's.
//!
//! The properties: the server never receives a byte the client did not
//! send, nor before the client sent it; a close comes after every byte
//! sent before it; at the end, with no fault that changes bytes or ends
//! the connection, both sides finish, and a bit flipped in a record keeps
//! the server from finishing (`World::judge`).

use crate::explore::{Bounds, Scenario, Seen, Stepped};
use crate::world::{Course, Flip, World, TLS_BUFS};
use longshore_common::sim::choose::Chooser;
use longshore_common::sim::digest::Digest;
use longshore_common::sim::digest::Digester;
use longshore_common::sim::Faults;

pub const HOLDS: &str = "the streams deliver what was sent, or end with an error";
const INVARIANTS: [&str; 1] = [HOLDS];

pub const FINISHED: &str = "both sides finished";
pub const FLIPPED_DURING: &str = "a bit flipped during the handshake";
pub const FLIPPED_AFTER: &str = "a bit flipped in a record";
pub const RESET: &str = "the connection was reset";
const CASES: [&str; 4] = [FINISHED, FLIPPED_DURING, FLIPPED_AFTER, RESET];

/// What the network does wrong: flipped bits, connections reset, short
/// sends, partial receives, completions held back.
pub const NETWORK: Faults = Faults::NONE
    .with_bit_flip(100_000)
    .with_reset(20_000)
    .with_short_send(200_000)
    .with_partial_recv(200_000)
    .with_delay(100_000);

/// An exploration of a stream pair under `faults`, within `bounds`.
#[derive(Clone)]
pub struct Pairs {
    bounds: Bounds,
    faults: Faults,
    cases: &'static [&'static str],
}

impl Pairs {
    pub fn new(faults: Faults, bounds: Bounds) -> Pairs {
        Pairs {
            bounds,
            faults,
            cases: &[],
        }
    }

    /// Require these cases to be reached.
    pub fn cases(mut self, cases: &'static [&'static str]) -> Pairs {
        self.cases = cases;
        self
    }
}

impl Scenario for Pairs {
    type Run = World;

    fn build(&self, chooser: Chooser) -> World {
        World::new(chooser, self.faults)
    }

    fn chooser<'r>(&self, w: &'r World) -> &'r Chooser {
        w.io.chooser()
    }

    /// Every handshake holds AWS-LC's own memory: replayed, not walked.
    fn in_arena(&self) -> bool {
        false
    }

    fn step(&self, w: &mut World) -> Stepped {
        let outcome = if w.over() { w.judge() } else { w.tick() };
        match outcome {
            Ok(()) if w.over() && !w.ended && w.judge().is_ok() => {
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

    fn digest(&self, w: &World, d: &mut Digester) {
        let World {
            io,
            client,
            server,
            out,
            c,
            s,
            given,
            got,
            reset,
            flip,
            // How far the chooser's decisions have been looked through:
            // all of them, at every quiet point.
            looked: _,
            broken,
            ended,
        } = w;
        // The TLS buffers by the bytes the streams will read again: what
        // else is in them, spent ciphertext and opened records, is written
        // before it is read.
        io.digest_except(&TLS_BUFS, d);
        for (b, from, to) in client.live().into_iter().chain(server.live()) {
            d.add(&(b, from, to));
            d.add(&io.peek(b)[from as usize..to as usize]);
        }
        client.digest(d);
        server.digest(d);
        out.digest(d);
        d.add(&(c, s, given, got, reset, flip, broken.is_some(), ended));
    }

    fn seen(&self, w: &World) -> Seen {
        let mut seen = Seen::new().settled(w.ended);
        if w.broken.is_some() {
            seen = seen.broken(0);
        }
        let reached = [
            w.c == Course::Finished && w.s == Course::Finished,
            w.flip == Some(Flip::During) && w.over(),
            w.flip == Some(Flip::After) && w.over(),
            w.reset,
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

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
