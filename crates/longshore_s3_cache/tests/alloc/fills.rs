// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Nothing is allocated after the fills are made: paths are asked
//! about, blocks are fetched from the origin into the store's chunks,
//! fetches wait their turn and are started, slow ones are asked for a
//! second time, requests wait, leave and are answered, objects are forgotten and learned anew, on a quiet
//! network and on one with faults, under the guard.

use longshore_common::io::alloc_guard::sealed;
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillSizes, Fills, Outcome, Parts};
use longshore_s3_cache::store::{Clock, Path};

#[path = "../common/origin.rs"]
#[expect(
    dead_code,
    reason = "shared with the fills' tests; the allocation test uses part of it"
)]
mod origin;

use origin::{body, World, BLOCK, STEPS};

const WHOLE: usize = BLOCK as usize;
/// The objects at the origin and how long each is: three blocks, two,
/// and less than one.
const OBJECTS: [(&str, usize); 3] = [("a", 2 * WHOLE + 1000), ("b", WHOLE + 7), ("c", 900)];
/// The paths asked about: the objects, and two that are not there.
const KEYS: [&str; 5] = ["a", "b", "c", "x", "y"];
/// Every block of the objects.
const BLOCKS: [(&str, u32); 6] = [("a", 0), ("a", 1), ("a", 2), ("b", 0), ("b", 1), ("c", 0)];
/// Requests that ask about one path in a round, and that want one block.
const ASKING: u32 = 3;
const WANTING: u32 = 4;

/// Answers taken, by what they said, and requests that left.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Tally {
    filled: u32,
    missing: u32,
    lost: u32,
    other: u32,
    left: u32,
}

/// Fills beside the rig's world, and what came of their requests.
struct Bench {
    w: World,
    fills: Fills,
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
    /// The objects stored at the origin, and fills that have fetched
    /// nothing. Everything is allocated here.
    fn new(seed: u64, faults: Faults, sizes: FillSizes) -> Bench {
        let mut w = World::new(seed, faults, 16);
        for (at, (key, len)) in OBJECTS.iter().enumerate() {
            let _: Vec<u8> = w.put(key, &body(at as u8, *len));
        }
        Bench {
            w,
            fills: Fills::new(sizes),
            tag: 0,
            tally: Tally::default(),
        }
    }

    /// Each path is asked about by [`ASKING`] requests, the second of
    /// which leaves. Whether each found a place to wait.
    fn sights(&mut self) -> bool {
        for key in KEYS {
            for nth in 0..ASKING {
                self.tag += 1;
                let seen = self
                    .fills
                    .sight(&mut parts(&mut self.w), path(key), self.tag);
                let Ok(waiter) = seen else {
                    return false;
                };
                if nth == 1 {
                    self.tally.left += u32::from(self.fills.leave(waiter));
                }
            }
        }
        true
    }

    /// Each block of a path the store knows is wanted by [`WANTING`]
    /// requests, the third of which leaves. Whether each found a place
    /// to wait.
    fn wants(&mut self) -> bool {
        for (key, block) in BLOCKS {
            // Not known: on a network with faults its sight was lost.
            let known = self.w.store.known(path(key));
            let Some(version) = known.map(|known| known.version()) else {
                continue;
            };
            for nth in 0..WANTING {
                self.tag += 1;
                let of = (version, block);
                let wanted = self
                    .fills
                    .want(&mut parts(&mut self.w), path(key), of, self.tag);
                let Ok(waiter) = wanted else {
                    return false;
                };
                if nth == 2 {
                    self.tally.left += u32::from(self.fills.leave(waiter));
                }
            }
        }
        true
    }

    /// Turn the backend until the fills are at rest, every operation
    /// that ends handed to them, what waits started and every answer
    /// taken. Whether they got there with their books in order.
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
                    Outcome::Failed(Failure::Origin(404)) => &mut self.tally.missing,
                    Outcome::Failed(Failure::Transport) => &mut self.tally.lost,
                    Outcome::Failed(
                        Failure::Origin(_) | Failure::Changed | Failure::Body | Failure::Unkept,
                    ) => &mut self.tally.other,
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

    /// `rounds` rounds of sights, then of blocks. Before every second
    /// one the store forgets the objects: they are learned anew and
    /// their blocks fetched afresh, and in the others confirmed and
    /// their blocks fetched over the ones cached.
    fn rounds(&mut self, rounds: u32) -> Result<(), &'static str> {
        for round in 0..rounds {
            if round % 2 == 1 {
                for (key, _) in OBJECTS {
                    let _: bool = self.w.store.forget(&mut self.w.x, path(key));
                }
            }
            if !self.sights() {
                return Err("a sight was not taken");
            }
            if !self.rest() {
                return Err("the sights did not come to rest");
            }
            if !self.wants() {
                return Err("a block was not taken");
            }
            if !self.rest() {
                return Err("the blocks did not come to rest");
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
        u64::from(t.filled + t.missing + t.lost + t.other)
    }
}

#[test]
fn fills_allocate_nothing_after_they_are_made() {
    const ROUNDS: u32 = 8;
    let mut b = Bench::new(1, Faults::default(), FillSizes::new(8, 64));
    let ran = sealed(|| b.rounds(ROUNDS));
    assert_eq!(ran, Ok(()), "{:?}", b.tally);
    // A round: three objects seen and two paths missing, by two
    // requests each that stayed, and six blocks for three each.
    let wanted = Tally {
        filled: ROUNDS * (3 * (ASKING - 1) + 6 * (WANTING - 1)),
        missing: ROUNDS * 2 * (ASKING - 1),
        lost: 0,
        other: 0,
        left: ROUNDS * (5 + 6),
    };
    assert_eq!(b.tally, wanted);
    assert_eq!(b.answered() + u64::from(b.tally.left), b.tag);
    let counts = b.fills.counts();
    let (sights, blocks) = (u64::from(ROUNDS) * 5, u64::from(ROUNDS) * 6);
    assert_eq!((counts.sights(), counts.blocks()), (sights, blocks));
    let (filled, refused) = (u64::from(ROUNDS) * 9, u64::from(ROUNDS) * 2);
    assert_eq!((counts.filled(), counts.refused()), (filled, refused));
    assert_eq!((counts.lost(), counts.wrong(), counts.unkept()), (0, 0, 0));
    // Learned once, and anew in each round the store had forgotten.
    let versions = 3 * (1 + u64::from(ROUNDS) / 2);
    assert_eq!(b.w.store.counts().versions(), versions);
    // Every block is cached, and is the object's bytes.
    assert_eq!(b.w.store.memory_blocks(), BLOCKS.len());
    for (at, (key, len)) in OBJECTS.iter().enumerate() {
        let bytes = body(at as u8, *len);
        let known = b.w.store.known(path(key)).expect("an object learned");
        let (version, size) = (known.version(), known.size());
        assert_eq!(size, *len as u64);
        for (block, want) in bytes.chunks(WHOLE).enumerate() {
            let found = b.w.store.find(&mut b.w.x, version, block as u32);
            let chunk = found.expect("a block cached");
            let got = &longshore_common::io::Io::buf(&mut b.w.io, chunk.buf())[..want.len()];
            assert!(got == want, "{key} block {block}");
            let _: bool = b.w.store.release(&mut b.w.x, chunk);
        }
    }
}

/// Two fetches in flight at once, and room for the rest of a round to
/// wait: the sights of five paths, then the six blocks.
#[test]
fn fills_that_wait_their_turn_allocate_nothing() {
    const ROUNDS: u32 = 4;
    let sizes = FillSizes::new(2, 64).with_room(8);
    let mut b = Bench::new(2, Faults::default(), sizes);
    let ran = sealed(|| b.rounds(ROUNDS));
    assert_eq!(ran, Ok(()), "{:?}", b.tally);
    // Whoever stayed was answered as on fills with no bound to wait at.
    let wanted = Tally {
        filled: ROUNDS * (3 * (ASKING - 1) + 6 * (WANTING - 1)),
        missing: ROUNDS * 2 * (ASKING - 1),
        lost: 0,
        other: 0,
        left: ROUNDS * (5 + 6),
    };
    assert_eq!(b.tally, wanted);
    assert_eq!(b.answered() + u64::from(b.tally.left), b.tag);
    // A round: three of the five sights waited, and four of the six
    // blocks; each was started in its turn.
    let (counts, rounds) = (b.fills.counts(), u64::from(ROUNDS));
    assert!(counts.waited() > 0);
    assert_eq!(counts.waited(), rounds * (3 + 4));
    assert_eq!((counts.sights(), counts.blocks()), (rounds * 5, rounds * 6));
    assert_eq!(
        (counts.filled(), counts.refused()),
        (rounds * 9, rounds * 2)
    );
    assert_eq!((b.fills.queued(), b.fills.in_flight()), (0, 0));
    assert_eq!(b.w.store.memory_blocks(), BLOCKS.len());
}

/// Two requests for a block hang at the origin: each block is asked for
/// a second time, the second brings it, and the first runs to its end.
#[test]
fn fills_that_race_allocate_nothing() {
    let sizes = FillSizes::new(8, 64).with_races(4).with_attempts(1);
    let mut b = Bench::new(3, Faults::default(), sizes);
    let ran = sealed(|| {
        if !b.sights() || !b.rest() {
            return Err("the sights");
        }
        b.w.server.script(Behavior::Stall);
        b.w.server.script(Behavior::Stall);
        if !b.wants() || !b.rest() {
            return Err("the blocks");
        }
        Ok(())
    });
    assert_eq!(ran, Ok(()), "{:?}", b.tally);
    let wanted = Tally {
        filled: 3 * (ASKING - 1) + 6 * (WANTING - 1),
        missing: 2 * (ASKING - 1),
        lost: 0,
        other: 0,
        left: 5 + 6,
    };
    assert_eq!(b.tally, wanted);
    let counts = b.fills.counts();
    assert_eq!((counts.races(), counts.raced(), counts.lost()), (2, 2, 0));
    assert_eq!((b.fills.racing(), b.fills.in_flight()), (0, 0));
    assert_eq!(b.w.store.memory_blocks(), BLOCKS.len());
    assert_eq!(b.w.x.free_count(), 16 - BLOCKS.len());
}

/// Resets, short sends, partial receives and delays. With the attempts
/// the origin's store has, requests are sent again; with one attempt a
/// fetch, some get no answer.
#[test]
fn fills_on_a_network_with_faults_allocate_nothing() {
    const ROUNDS: u32 = 3;
    let faults = Faults::NONE
        .with_reset(20_000)
        .with_short_send(200_000)
        .with_partial_recv(200_000)
        .with_delay(200_000);
    let (mut all, mut again) = (Tally::default(), 0);
    for seed in 0..8 {
        let once = seed % 2 == 1;
        let attempts = if once { 1 } else { u32::MAX };
        let sizes = FillSizes::new(8, 64).with_attempts(attempts);
        let mut b = Bench::new(seed, faults, sizes);
        let before = b.w.server.requests();
        let ran = sealed(|| b.rounds(ROUNDS));
        assert_eq!(ran, Ok(()), "seed {seed}: {:?}", b.tally);
        // Whoever stayed was answered, whatever the network did.
        assert_eq!(b.answered() + u64::from(b.tally.left), b.tag, "seed {seed}");
        assert_eq!(b.tally.other, 0, "seed {seed}: {:?}", b.tally);
        let counts = b.fills.counts();
        let (began, received) = (counts.sights() + counts.blocks(), b.w.server.requests());
        let ended = counts.filled() + counts.refused() + counts.lost();
        assert_eq!(began, ended, "seed {seed}");
        // Requests the origin received beyond one a fetch were sent again.
        if !once {
            again += (received - before).saturating_sub(began);
        }
        all.filled += b.tally.filled;
        all.missing += b.tally.missing;
        all.lost += b.tally.lost;
    }
    assert!(all.filled > 300 && all.missing > 50, "{all:?}");
    assert!(all.lost > 0 && again > 0, "{all:?}, {again} sent again");
}
