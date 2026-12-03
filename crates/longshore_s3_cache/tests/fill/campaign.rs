// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A campaign against an origin that misbehaves, by seed: requests for
//! paths and blocks come, wait and leave, while the origin stalls,
//! resets, cuts bodies short, answers with other ranges and with
//! statuses, and its objects are stored anew and erased underneath; on
//! a quiet network and on one with faults.
//!
//! Whatever happens, each request that stays is answered once and none
//! that left; every block the store holds is the bytes of the object
//! its version names; the books of fills and store agree after every
//! call; and at the end the fills are at rest with no chunk kept.

use super::drive::{Drive, WHOLE};
use super::origin::{body, World, STEPS};
use longshore_common::io::Io;
use longshore_common::sim::Faults;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillCounts, FillError, FillSizes, Outcome, Waiter};
use longshore_s3_cache::store::{block_count, block_len, Path};

const KEYS: [&str; 4] = ["k0", "k1", "k2", "k3"];
const CHUNKS: u32 = 6;
/// The lengths an object is stored with: none, less than a block, a
/// block, and more, on and off a block's end.
const SIZES: [usize; 6] = [0, 900, WHOLE, WHOLE + 100, 2 * WHOLE + 1000, 3 * WHOLE];
/// What the origin is told to do with a request to come.
const ILLS: [Behavior; 11] = [
    Behavior::Stall,
    Behavior::Stall,
    Behavior::CloseBeforeResponse,
    Behavior::TruncateBody,
    Behavior::HalfRange,
    Behavior::HalfRange,
    Behavior::HalfRange,
    Behavior::IgnoreRange,
    Behavior::Status(503),
    Behavior::Status(500),
    Behavior::Status(403),
];

/// Numbers by seed: SplitMix64.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }
}

/// What came of a campaign's requests.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Tally {
    pub filled: u32,
    pub changed: u32,
    pub gone: u32,
    pub refused: u32,
    pub wrong: u32,
    pub lost: u32,
    pub unkept: u32,
    pub left: u32,
    /// Requests that found no place: no room for a fetch, for a waiter,
    /// no chunk; and those for a block the object has not.
    pub full: u32,
    pub crowded: u32,
    pub chunkless: u32,
    pub past: u32,
}

/// How a campaign ran: what replays, and what it reached.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ran {
    pub hash: u64,
    pub now: u64,
    pub counts: FillCounts,
    pub tally: Tally,
}

struct Campaign {
    d: Drive,
    rng: Rng,
    /// Every object the origin was given, by the ETag it gave it.
    history: Vec<(Vec<u8>, Vec<u8>)>,
    /// Requests that wait.
    pending: Vec<(u64, Waiter)>,
    tag: u64,
    /// The origin's count of requests when it was last told to misbehave.
    scripted: u64,
    tally: Tally,
}

impl Campaign {
    fn new(seed: u64, faults: Faults) -> Campaign {
        // One request a fetch on odd seeds: what the origin's store would
        // send again is told as it is.
        let attempts = if seed % 2 == 1 { 1 } else { 4 };
        let sizes = FillSizes::new(3, 24)
            .with_room(3)
            .with_races(2)
            .with_attempts(attempts);
        let mut campaign = Campaign {
            d: Drive::on(World::new(seed, faults, CHUNKS), sizes),
            rng: Rng(seed),
            history: Vec::new(),
            pending: Vec::new(),
            tag: 0,
            scripted: 0,
            tally: Tally::default(),
        };
        for key in 0..KEYS.len() {
            campaign.store(key);
        }
        campaign
    }

    /// Store an object of a length and bytes of its own at key `key`.
    fn store(&mut self, key: usize) {
        let len = SIZES[self.rng.below(SIZES.len() as u64) as usize];
        let bytes = body(self.history.len() as u8, len);
        let etag = self.d.w.put(KEYS[key], &bytes);
        self.history.push((etag, bytes));
    }

    /// A request for the path at a key, if the cache does not know it,
    /// or now and then to ask again; else for one of its blocks, or the
    /// one past its last.
    fn request(&mut self) {
        let key = KEYS[self.rng.below(4) as usize];
        self.tag += 1;
        let known = self.d.w.store.known(Path::new(0, key.as_bytes()));
        let blocks = known.map(|known| block_count(known.size(), WHOLE as u32));
        let asked = match blocks {
            Some(blocks) if self.rng.below(10) != 0 => {
                // Now and then the block past the last.
                let past = self.rng.below(8) == 0 || blocks == 0;
                let block = if past { blocks } else { self.rng.below(blocks) } as u32;
                let wanted = self.d.want(key, block, self.tag);
                assert_eq!(
                    wanted == Err(FillError::NoSuchBlock),
                    u64::from(block) == blocks
                );
                wanted
            }
            Some(_) | None => self.d.sight(key, self.tag),
        };
        let count = match asked {
            Ok(waiter) => return self.pending.push((self.tag, waiter)),
            Err(FillError::Fills) => &mut self.tally.full,
            Err(FillError::Waiters) => &mut self.tally.crowded,
            Err(FillError::Chunk) => &mut self.tally.chunkless,
            Err(FillError::NoSuchBlock) => &mut self.tally.past,
            Err(
                why @ (FillError::Key
                | FillError::Origin
                | FillError::Stale
                | FillError::Buffer
                | FillError::Refused(_)),
            ) => panic!("request {} refused: {why:?}", self.tag),
        };
        *count += 1;
    }

    /// One of the requests that wait goes away.
    fn leave(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let at = self.rng.below(self.pending.len() as u64) as usize;
        let (tag, waiter) = self.pending.swap_remove(at);
        assert!(self.d.fills.leave(waiter), "request {tag} waited");
        self.tally.left += 1;
    }

    /// The origin is told how to treat a request to come, if it has
    /// taken one since it was last told.
    fn misbehave(&mut self) {
        let requests = self.d.w.server.requests();
        if requests > self.scripted {
            let ill = ILLS[self.rng.below(ILLS.len() as u64) as usize];
            self.d.w.server.script(ill);
            self.scripted = requests;
        }
    }

    /// An object is stored anew at the origin, or erased there.
    fn change(&mut self) {
        let key = self.rng.below(4) as usize;
        if self.rng.below(10) < 8 {
            self.store(key);
        } else {
            self.d.w.erase(KEYS[key]);
        }
    }

    /// One turn of the backend: each answer is of a request that waits.
    fn turn(&mut self) {
        self.d.turn();
        for (tag, outcome) in self.d.answers.drain(..) {
            let at = self.pending.iter().position(|(waits, _)| *waits == tag);
            let at = at.unwrap_or_else(|| panic!("request {tag} does not wait: {outcome:?}"));
            let _: (u64, Waiter) = self.pending.swap_remove(at);
            let count = match outcome {
                Outcome::Filled => &mut self.tally.filled,
                Outcome::Failed(Failure::Changed) => &mut self.tally.changed,
                Outcome::Failed(Failure::Origin(404)) => &mut self.tally.gone,
                Outcome::Failed(Failure::Origin(_)) => &mut self.tally.refused,
                Outcome::Failed(Failure::Body) => &mut self.tally.wrong,
                Outcome::Failed(Failure::Transport) => &mut self.tally.lost,
                Outcome::Failed(Failure::Unkept) => &mut self.tally.unkept,
            };
            *count += 1;
        }
    }

    /// Every block the store holds is the bytes of the object its
    /// version names.
    fn check(&mut self) {
        for key in KEYS {
            let Some(known) = self.d.w.store.known(Path::new(0, key.as_bytes())) else {
                continue;
            };
            let (version, size) = (known.version(), known.size());
            let named = |(etag, _): &&(Vec<u8>, Vec<u8>)| etag.as_slice() == known.etag();
            let object = self.history.iter().find(named);
            let bytes = object.expect("an object the origin was given").1.clone();
            assert_eq!(size, bytes.len() as u64, "{key}");
            for block in 0..block_count(size, WHOLE as u32) {
                let len = block_len(size, WHOLE as u32, block) as usize;
                let Some(cached) = self.d.cached(version, block as u32, len) else {
                    continue;
                };
                let from = block as usize * WHOLE;
                assert!(cached == bytes[from..from + len], "{key} block {block}");
            }
        }
    }

    /// `steps` steps, each some turns of the backend; then to rest.
    fn run(mut self, steps: u32) -> Ran {
        for step in 0..steps {
            match self.rng.below(100) {
                // A burst of requests more often than a single one.
                0..=59 => (0..=self.rng.below(8)).for_each(|_| self.request()),
                60..=69 => self.leave(),
                70..=84 => self.misbehave(),
                85..=92 => self.change(),
                _ => {}
            }
            for _ in 0..self.rng.below(5) {
                self.turn();
            }
            if step % 16 == 0 {
                self.check();
            }
        }
        for _ in 0..STEPS {
            if self.d.fills.at_rest() {
                break;
            }
            self.turn();
        }
        assert!(self.d.fills.at_rest() && self.pending.is_empty());
        self.check();
        let kept = self.d.w.store.memory_blocks();
        assert_eq!(self.d.free_chunks() + kept, CHUNKS as usize);
        Ran {
            hash: self.d.w.io.trace_hash(),
            now: self.d.w.io.now_ns(),
            counts: self.d.fills.counts(),
            tally: self.tally,
        }
    }
}

/// The campaign of `seed`, on a quiet network or on one with resets,
/// short sends, receives in parts and delays.
pub fn campaign(seed: u64, faulty: bool) -> Ran {
    let faults = if faulty {
        Faults::NONE
            .with_reset(20_000)
            .with_short_send(200_000)
            .with_partial_recv(200_000)
            .with_delay(200_000)
    } else {
        Faults::default()
    };
    Campaign::new(seed, faults).run(60)
}

/// The campaigns of `seeds`: the first replays, each is another run,
/// and between them every way a fetch ends was met, with the bound,
/// the room and the race all at work.
fn campaigns(seeds: core::ops::RangeInclusive<u64>, faulty: bool) {
    let rans: Vec<Ran> = seeds.clone().map(|seed| campaign(seed, faulty)).collect();
    assert_eq!(campaign(*seeds.start(), faulty), rans[0]);
    for (nth, ran) in rans.iter().enumerate() {
        assert!(rans[..nth].iter().all(|other| other.hash != ran.hash));
    }
    let sum = |of: fn(&Ran) -> u64| rans.iter().map(of).sum::<u64>();
    let met = [
        ("filled", sum(|ran| u64::from(ran.tally.filled))),
        ("changed", sum(|ran| u64::from(ran.tally.changed))),
        ("gone", sum(|ran| u64::from(ran.tally.gone))),
        ("refused", sum(|ran| u64::from(ran.tally.refused))),
        ("wrong", sum(|ran| u64::from(ran.tally.wrong))),
        ("lost", sum(|ran| u64::from(ran.tally.lost))),
        ("left", sum(|ran| u64::from(ran.tally.left))),
        ("no room", sum(|ran| u64::from(ran.tally.full))),
        ("past the end", sum(|ran| u64::from(ran.tally.past))),
        ("waited", sum(|ran| ran.counts.waited())),
        ("races", sum(|ran| ran.counts.races())),
        ("raced", sum(|ran| ran.counts.raced())),
    ];
    for (what, times) in met {
        assert!(times > 0, "never {what}: {met:?}");
    }
    assert!(met[0].1 > 150, "{met:?}");
}

#[test]
fn a_faulty_origin_never_leaves_a_wrong_byte_or_a_request_unanswered() {
    campaigns(1..=4, false);
}

#[test]
fn nor_does_it_on_a_network_with_faults() {
    campaigns(5..=8, true);
}
