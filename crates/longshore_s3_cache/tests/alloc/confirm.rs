// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Nothing is allocated after the modes and the fills are made: a mode
//! file is read, each key's mode found and what a hit does decided, and
//! paths are confirmed, found changed and learned anew, and found gone,
//! by requests that wait, leave and are answered, on a quiet network and
//! on one with faults, under the guard.

use longshore_common::io::alloc_guard::sealed;
use longshore_common::io::Io;
use longshore_common::sim::{Faults, SimIo};
use longshore_s3_cache::fill::{Failure, FillSizes, Fills, Outcome, Parts};
use longshore_s3_cache::modes::{fresh, sent_from, Freshness, Mode, Modes, ModesSizes};
use longshore_s3_cache::store::{Clock, Path};

#[path = "../common/origin.rs"]
#[expect(
    dead_code,
    reason = "shared with the fills' tests; the allocation test uses part of it"
)]
#[expect(
    clippy::duplicate_mod,
    reason = "the allocation test of the fills takes the rig too, as a module of its own"
)]
mod origin;

use origin::{body, World, BLOCK, STEPS};

const WHOLE: usize = BLOCK as usize;
/// The objects at the origin and how long each is.
const OBJECTS: [(&str, usize); 3] = [("a", 2 * WHOLE + 1000), ("b", WHOLE + 7), ("c", 900)];
/// A path the cache is told of that the origin does not have.
const GONE: &str = "x";
/// A mode for each, and one for the rest of the origin.
const MODES: &[u8] = b"0:a validate\n0:b ttl=1ms\n0:c through\n0: immutable\n";
/// Requests that confirm one path in a round, the second of which
/// leaves.
const ASKING: u32 = 3;

/// Answers taken, by what they said, and requests that left.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Tally {
    filled: u32,
    changed: u32,
    missing: u32,
    lost: u32,
    other: u32,
    left: u32,
    /// Hits that would be served, and that would confirm first.
    serve: u32,
    confirm: u32,
}

/// Fills and modes beside the rig's world, and what came of their
/// requests.
struct Bench {
    w: World,
    fills: Fills,
    modes: Modes,
    tag: u64,
    tally: Tally,
}

fn parts(w: &mut World) -> Parts<'_, SimIo, Clock> {
    Parts::new(&mut w.io, &mut w.x, &mut w.store, &mut w.origins)
}

fn path(key: &str) -> Path<'_> {
    Path::new(0, key.as_bytes())
}

impl Bench {
    /// The objects stored at the origin and known to the cache. Everything
    /// is allocated here.
    fn new(seed: u64, faults: Faults, sizes: FillSizes) -> Bench {
        let mut w = World::new(seed, Faults::NONE, 16);
        for (at, (key, len)) in OBJECTS.iter().enumerate() {
            let etag = w.put(key, &body(at as u8, *len));
            let now = w.io.now_ns();
            let learned = w
                .store
                .learn(&mut w.x, path(key), (&etag, *len as u64), now);
            assert!(learned.is_ok());
        }
        w.io.set_faults(faults);
        Bench {
            w,
            fills: Fills::new(sizes),
            modes: Modes::new(ModesSizes::new(8)),
            tag: 0,
            tally: Tally::default(),
        }
    }

    /// Each path is decided as a hit would, and confirmed by [`ASKING`]
    /// requests. Whether each found a place to wait.
    fn confirms(&mut self) -> bool {
        let now = self.w.io.now_ns();
        for key in OBJECTS.map(|(key, _)| key).into_iter().chain([GONE]) {
            let known = self.w.store.known(path(key));
            let (Some(mode), Some(known)) = (self.modes.mode(0, key.as_bytes()), known) else {
                return false;
            };
            let version = known.version();
            match fresh(mode, known.confirmed_ns(), now) {
                Freshness::Serve => self.tally.serve += 1,
                Freshness::Confirm => self.tally.confirm += 1,
            }
            // Each takes the answer of a question already sent as its
            // mode lets it.
            let from = sent_from(mode, now);
            for nth in 0..ASKING {
                self.tag += 1;
                let on = &mut parts(&mut self.w);
                let asked = self
                    .fills
                    .confirm_from(on, path(key), version, self.tag, from);
                let Ok(waiter) = asked else {
                    return false;
                };
                if nth == 1 {
                    self.tally.left += u32::from(self.fills.leave(waiter));
                }
            }
        }
        true
    }

    /// Turn the backend until the fills are at rest. Whether they got
    /// there with their books in order.
    fn rest(&mut self) -> bool {
        for _ in 0..STEPS {
            while let Some(done) = self.w.poll() {
                if !self.fills.on_done(&mut parts(&mut self.w), done) {
                    return false;
                }
            }
            self.fills.poll(&mut parts(&mut self.w));
            while let Some((_, outcome)) = self.fills.next_answer() {
                let count = match outcome {
                    Outcome::Filled => &mut self.tally.filled,
                    Outcome::Failed(Failure::Changed) => &mut self.tally.changed,
                    Outcome::Failed(Failure::Origin(404)) => &mut self.tally.missing,
                    Outcome::Failed(Failure::Transport) => &mut self.tally.lost,
                    Outcome::Failed(Failure::Origin(_) | Failure::Body | Failure::Unkept) => {
                        &mut self.tally.other
                    }
                };
                *count += 1;
            }
            if self.fills.audit(&self.w.x).is_err() {
                return false;
            }
            if self.fills.at_rest() {
                return true;
            }
            self.w.step();
        }
        false
    }

    /// `rounds` rounds. The mode file is read again first. In each
    /// round the cache is told of a path the origin does not have; in
    /// every second one it is told of an ETag of each object that the
    /// origin never gave.
    fn rounds(&mut self, rounds: u32) -> Result<(), &'static str> {
        if self.modes.load(MODES).is_err() || self.modes.mode(0, b"zz") != Some(Mode::Immutable) {
            return Err("the mode file");
        }
        for round in 0..rounds {
            let now = self.w.io.now_ns();
            let mut told = |key: &'static str, etag: &[u8], size| {
                self.w
                    .store
                    .learn(&mut self.w.x, path(key), (etag, size), now)
                    .is_ok()
            };
            if !told(GONE, b"\"gone\"", 10) {
                return Err("a path that is gone");
            }
            if round % 2 == 1
                && !OBJECTS
                    .iter()
                    .all(|(key, len)| told(key, b"\"old\"", *len as u64))
            {
                return Err("an ETag the origin never gave");
            }
            if !self.confirms() {
                return Err("a question was not taken");
            }
            if !self.rest() {
                return Err("the questions did not come to rest");
            }
            if self.w.store.audit(&self.w.x, &[]).is_err() {
                return Err("the store's books");
            }
        }
        Ok(())
    }

    /// Requests that waited to the end, each of which was answered.
    fn answered(&self) -> u64 {
        let t = self.tally;
        u64::from(t.filled + t.changed + t.missing + t.lost + t.other)
    }
}

#[test]
fn confirming_allocates_nothing_after_the_fills_are_made() {
    const ROUNDS: u32 = 8;
    let mut b = Bench::new(1, Faults::NONE, FillSizes::new(8, 64).with_attempts(1));
    let ran = sealed(|| b.rounds(ROUNDS));
    assert_eq!(ran, Ok(()), "{:?}", b.tally);
    // A round: four paths, each by two requests that stayed. The
    // objects are the same in every first round and another in every
    // second; the one path is gone in every round.
    let (half, stayed) = (ROUNDS / 2, ASKING - 1);
    assert_eq!(
        (b.tally.filled, b.tally.changed, b.tally.missing),
        (half * 3 * stayed, half * 3 * stayed, ROUNDS * stayed)
    );
    assert_eq!(
        (b.tally.lost, b.tally.other, b.tally.left),
        (0, 0, ROUNDS * 4)
    );
    assert_eq!(b.answered() + u64::from(b.tally.left), b.tag);
    assert_eq!(b.tally.serve + b.tally.confirm, ROUNDS * 4);
    assert!(b.tally.serve > 0 && b.tally.confirm > 0, "{:?}", b.tally);
    // Under `validate` each request asks its own question; under the
    // other modes the three share one.
    let counts = b.fills.counts();
    let each = u64::from(ASKING) + 3;
    assert_eq!(
        (counts.confirms(), counts.sights()),
        (u64::from(ROUNDS) * each, 0)
    );
    // Each object is known as the origin has it, and the gone one not.
    assert_eq!(b.w.store.paths(), OBJECTS.len());
    for (key, len) in OBJECTS {
        let known = b.w.store.known(path(key)).expect("an object known");
        assert_eq!(known.size(), len as u64);
        assert_ne!(known.etag(), b"\"old\"");
    }
}

#[test]
fn confirming_on_a_network_with_faults_allocates_nothing() {
    let faults = Faults::NONE
        .with_reset(20_000)
        .with_short_send(200_000)
        .with_partial_recv(200_000)
        .with_delay(200_000);
    let mut lost = 0;
    for seed in 0..8 {
        let sizes = FillSizes::new(8, 64).with_attempts(1);
        let mut b = Bench::new(seed, faults, sizes);
        let ran = sealed(|| b.rounds(4));
        assert_eq!(ran, Ok(()), "seed {seed}: {:?}", b.tally);
        // Whoever stayed was answered, whatever the network did.
        assert_eq!(b.answered() + u64::from(b.tally.left), b.tag, "seed {seed}");
        assert_eq!(b.tally.other, 0, "seed {seed}: {:?}", b.tally);
        lost += b.tally.lost;
    }
    assert!(lost > 0, "some question got no answer");
}
