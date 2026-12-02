// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The fills' paths on a network with faults: sights, blocks of two
//! objects, one of them changed behind the cache, and a request that
//! hangs at the origin, through resets, short sends, partial receives
//! and delays. Whatever the network does, a seed's run replays, every
//! request that stayed is answered once, what the store holds is the
//! origin's bytes, and no chunk is lost.

use super::drive::{Drive, WHOLE};
use super::origin::{body, World, STEPS};
use super::paths::{rest, Run};
use longshore_common::sim::Faults;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillSizes, Outcome};
use longshore_s3_cache::store::Path;
use std::collections::HashSet;

const CHUNKS: u32 = 12;
const SEEDS: u64 = 6;
/// No flipped bits: a range comes with no checksum to catch one.
const FAULTS: Faults = Faults::NONE
    .with_reset(20_000)
    .with_short_send(200_000)
    .with_partial_recv(200_000)
    .with_delay(200_000);
/// Four fetches in flight, room for the rest to wait, and a slow one
/// asked for a second time; a request is sent as often as the origin's
/// store sends one.
const SIZES: FillSizes = FillSizes::new(4, 32).with_room(8).with_races(1);
/// Three blocks, two, and two again for the object `a` changes to.
const LENS: [usize; 3] = [2 * WHOLE + 1000, WHOLE + 7, WHOLE + 500];

/// A workload on its way.
struct Work {
    d: Drive,
    /// Every object the origin has held: its key, ETag and bytes.
    held: Vec<(&'static str, Vec<u8>, Vec<u8>)>,
    /// The tag of the latest request: they are numbered from one.
    tag: u64,
    /// The requests that left.
    left: Vec<u64>,
}

impl Work {
    fn put(&mut self, key: &'static str, seed: u8, len: usize) {
        let bytes = body(seed, len);
        let etag = self.d.w.put(key, &bytes);
        assert!(self.held.iter().all(|(_, other, _)| *other != etag));
        self.held.push((key, etag, bytes));
    }

    /// A request asks which object is at `key`, and leaves if `leaves`:
    /// its tag.
    fn sight(&mut self, key: &str, leaves: bool) -> u64 {
        self.tag += 1;
        let waiter = self.d.sight(key, self.tag).expect("a place to wait");
        if leaves {
            assert!(self.d.fills.leave(waiter));
            self.d.audit();
            self.left.push(self.tag);
        }
        self.tag
    }

    /// A request for each of the first `most` blocks of the object at
    /// `key` as the store knows it: none if it knows none, its sight
    /// lost.
    fn blocks(&mut self, key: &str, most: u64) {
        let known = self.d.w.store.known(Path::new(0, key.as_bytes()));
        let blocks = known.map_or(0, |known| known.size().div_ceil(WHOLE as u64));
        for block in 0..blocks.min(most) {
            self.tag += 1;
            assert!(self.d.want(key, block as u32, self.tag).is_ok());
        }
    }

    /// Turn until the fills are at rest, the answers kept for the end.
    fn quiet(&mut self) {
        self.d.collect();
        for _ in 0..STEPS {
            if self.d.fills.at_rest() {
                return;
            }
            self.d.turn();
        }
        panic!("the fills did not come to rest in {STEPS} turns");
    }

    /// Every request that stayed was answered once, and none that left;
    /// every block memory holds is of an object the store knows, and is
    /// the bytes the origin held under that object's ETag.
    fn check(&mut self, run: &Run) {
        let mut answered: Vec<u64> = run.answers.iter().map(|(tag, _)| *tag).collect();
        answered.sort_unstable();
        let stayed = (1..=self.tag).filter(|tag| !self.left.contains(tag));
        assert_eq!(answered, stayed.collect::<Vec<u64>>());
        let mut cached = 0;
        for key in ["a", "b"] {
            let Some(known) = self.d.w.store.known(Path::new(0, key.as_bytes())) else {
                continue;
            };
            let (version, etag, size) = (known.version(), known.etag().to_vec(), known.size());
            let mut held = self.held.iter();
            let (_, _, bytes) = held
                .find(|(of, named, _)| *of == key && *named == etag)
                .expect("an object the origin held");
            assert_eq!(size, bytes.len() as u64, "{key}");
            for (block, wanted) in bytes.chunks(WHOLE).enumerate() {
                let found = self.d.cached(version, block as u32, wanted.len());
                if let Some(got) = found {
                    assert!(got == wanted, "{key}, block {block}");
                    cached += 1;
                }
            }
        }
        assert_eq!(cached, run.blocks, "a block of no object the store knows");
    }
}

/// The workload on a network seeded with `seed`: every answer it gave,
/// in the order they came.
fn run(seed: u64) -> Run {
    let d = Drive::on(World::new(seed, FAULTS, CHUNKS), SIZES);
    let (held, left) = (Vec::new(), Vec::new());
    let mut w = Work {
        d,
        held,
        tag: 0,
        left,
    };
    w.put("a", seed as u8, LENS[0]);
    w.put("b", seed as u8 + 50, LENS[1]);
    // Each path is asked about, and one where nothing is; one request
    // does not wait for its answer.
    for key in ["a", "b", "nope"] {
        let _: u64 = w.sight(key, false);
    }
    let _: u64 = w.sight("a", true);
    w.quiet();
    w.blocks("a", u64::MAX);
    w.blocks("b", u64::MAX);
    w.quiet();
    // `a` changes behind the cache: a fetch of a block of it finds out,
    // and the path is asked about again.
    w.put("a", seed as u8 + 100, LENS[2]);
    w.blocks("a", 1);
    w.quiet();
    let anew = w.sight("a", false);
    let _: u64 = w.sight("b", false);
    w.quiet();
    // The origin lets its next request hang.
    w.d.w.server.script(Behavior::Stall);
    w.blocks("a", u64::MAX);
    w.blocks("b", u64::MAX);
    let run = rest(&mut w.d, (0, 0));
    w.check(&run);
    // Seen well after it changed, `a` is the object the origin holds now.
    if run.answers.contains(&(anew, Outcome::Filled)) {
        let known = w.d.w.store.known(Path::new(0, b"a"));
        let etag = known.map(|known| known.etag().to_vec());
        assert_eq!(etag.as_ref(), Some(&w.held[2].1), "seed {seed}");
    }
    run
}

/// Answers by what they said, and what the fills counted.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Tally {
    filled: u64,
    changed: u64,
    missing: u64,
    lost: u64,
    races: u64,
    raced: u64,
    waited: u64,
    /// Requests the origin received beyond one a fetch, one a second
    /// request and the three that stored the objects: sent again.
    again: u64,
}

impl Tally {
    fn add(&mut self, seed: u64, run: &Run) {
        for (_, outcome) in &run.answers {
            let count = match outcome {
                Outcome::Filled => &mut self.filled,
                Outcome::Failed(Failure::Changed) => &mut self.changed,
                Outcome::Failed(Failure::Origin(404)) => &mut self.missing,
                Outcome::Failed(Failure::Transport) => &mut self.lost,
                Outcome::Failed(Failure::Origin(_) | Failure::Body | Failure::Unkept) => {
                    panic!("seed {seed}: {outcome:?}")
                }
            };
            *count += 1;
        }
        let counts = run.counts;
        self.races += counts.races();
        self.raced += counts.raced();
        self.waited += counts.waited();
        let once = counts.sights() + counts.blocks() + counts.races() + 3;
        self.again += run.sent.saturating_sub(once);
    }
}

#[test]
fn the_paths_replay_on_a_network_with_faults() {
    let (mut hashes, mut all) = (HashSet::new(), Tally::default());
    for seed in 0..SEEDS {
        let (first, again) = (run(seed), run(seed));
        assert_eq!(first, again, "seed {seed}: a run replays");
        assert!(hashes.insert(first.hash), "seed {seed}: another seed's run");
        all.add(seed, &first);
    }
    assert_eq!(hashes.len(), SEEDS as usize);
    // Most requests got their block or their path, whatever the network
    // did; each seed's run found the object changed, a path with no
    // object, a fetch that waited its turn and one asked a second time.
    assert!(all.filled >= 10 * SEEDS && all.lost < SEEDS, "{all:?}");
    assert!(all.changed > 0 && all.missing > 0, "{all:?}");
    assert!(all.waited > 0 && all.races > 0 && all.raced > 0, "{all:?}");
    // The request left hanging is sent again when the origin's store
    // gives it up, once a seed: the rest were sent again for a fault.
    assert!(all.again > SEEDS, "{all:?}");
}
