// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Drives that fail: every kind of fault the simulated disk has, at a
//! rate, under a workload of fills, reads, changes and evictions. Whatever
//! a drive does, a block the tier says it read is that block's bytes, a
//! block found in memory is too, and the books agree after every step.

use crate::deck::{self, Deck};
use crate::shelf::BLOCK;
use longshore_common::io::extents::Extent;
use longshore_common::sim::DiskFaults;
use longshore_s3_cache::store::{Clock, Fate, MemoryVictim, Placement, StoreEvent, Version};

const WHOLE: usize = BLOCK as usize;
const KEYS: [&str; 4] = ["a", "b", "c", "d"];

/// CLOCK, but every memory victim goes to disk whether it was read or
/// not, so that the drives see every block the workload makes.
pub struct Eager(Clock);

impl Eager {
    pub fn new(clock: Clock) -> Eager {
        Eager(clock)
    }
}

impl Placement for Eager {
    fn on_memory_hit(&mut self, chunk: u32) {
        self.0.on_memory_hit(chunk);
    }

    fn on_memory_admit(&mut self, chunk: u32) {
        self.0.on_memory_admit(chunk);
    }

    fn on_memory_leave(&mut self, chunk: u32) {
        self.0.on_memory_leave(chunk);
    }

    fn memory_victims(&mut self, out: &mut [MemoryVictim]) -> usize {
        let named = self.0.memory_victims(out);
        for victim in &mut out[..named] {
            *victim = MemoryVictim::new(victim.chunk(), Fate::Demote);
        }
        named
    }

    fn memory_to_save(&mut self, out: &mut [u32]) -> usize {
        self.0.memory_to_save(out)
    }

    fn on_disk_hit(&mut self, chunk: u32) -> bool {
        self.0.on_disk_hit(chunk)
    }

    fn on_disk_admit(&mut self, chunk: u32) {
        self.0.on_disk_admit(chunk);
    }

    fn on_disk_leave(&mut self, chunk: u32) {
        self.0.on_disk_leave(chunk);
    }

    fn disk_victims(&mut self, out: &mut [u32]) -> usize {
        self.0.disk_victims(out)
    }
}

/// Each kind of fault alone, one time in five, and all of them together.
fn campaigns() -> Vec<(&'static str, DiskFaults)> {
    let rate = 200_000;
    let none = DiskFaults::NONE;
    vec![
        ("no fault", none),
        ("short writes", none.with_short_write(rate)),
        ("torn writes, reported", none.with_torn_reported(rate)),
        ("torn writes, silent", none.with_torn_silent(rate)),
        ("lost writes, reported", none.with_lost_reported(rate)),
        ("lost writes, silent", none.with_lost_silent(rate)),
        ("misdirected writes", none.with_misdirected_write(rate)),
        ("read errors", none.with_read_error(rate)),
        ("flipped bits", none.with_bit_flip(rate)),
        (
            "everything",
            none.with_short_write(30_000)
                .with_torn_reported(30_000)
                .with_torn_silent(30_000)
                .with_lost_reported(30_000)
                .with_lost_silent(30_000)
                .with_misdirected_write(30_000)
                .with_read_error(30_000)
                .with_bit_flip(30_000),
        ),
    ]
}

/// A stream of numbers, the same each run.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Dice {
        Dice(seed)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// What a campaign counts.
#[derive(Default)]
struct Seen {
    /// Blocks read from disk and found to be theirs, and reads that the
    /// tier said gave nothing.
    read: u64,
    refused: u64,
    /// Blocks found in memory.
    found: u64,
    /// Faults the drives were made to have.
    faults: u64,
}

/// One run of the workload on drives with `faults`, from `seed`.
struct Run {
    d: Deck<Eager>,
    dice: Dice,
    /// Each key's version and how many blocks it has.
    known: [Option<(Version, u32)>; 4],
    /// Reads in flight: the chunk, and the block it is to hold.
    reading: Vec<(Extent, Version, u32)>,
    seen: Seen,
}

impl Run {
    fn new(faults: DiskFaults, seed: u64) -> Run {
        let sizes = deck::sizes(4, 4, (6, 2));
        let mut d = Deck::closed(sizes, Eager(Clock::with_disk(4, 6)), seed);
        d.open();
        d.io.set_disk_faults(faults);
        Run {
            d,
            dice: Dice(seed * 2 + 1),
            known: [None; 4],
            reading: Vec::new(),
            seen: Seen::default(),
        }
    }

    /// Every read that ended: its chunk holds its block, or the tier said
    /// it does not.
    fn take_events(&mut self) {
        for event in self.d.take() {
            let StoreEvent::Read { chunk, ok } = event else {
                panic!("{event:?}");
            };
            let mut k = 0;
            while k < self.reading.len() {
                let (of, version, block) = self.reading[k];
                if of != chunk {
                    k += 1;
                    continue;
                }
                let _: (Extent, Version, u32) = self.reading.remove(k);
                if ok {
                    assert!(
                        self.d.holds(chunk, version, block, WHOLE),
                        "a read gave bytes that are not block {block} of {version:?}"
                    );
                    self.seen.read += 1;
                } else {
                    self.seen.refused += 1;
                }
                let _: bool = self.d.s.release(chunk);
            }
        }
    }

    fn act(&mut self) {
        let k = self.dice.below(4) as usize;
        let key = KEYS[k];
        match self.dice.below(16) {
            0 => {
                let blocks = 1 + self.dice.below(3) as u32;
                let etag = format!("e{}", self.dice.below(2));
                if let Ok(version) = self.d.s.learn(key, &etag, u64::from(blocks)) {
                    self.known[k] = Some((version, blocks));
                }
            }
            1 => {
                if self.dice.below(4) == 0 && self.d.s.forget(key) {
                    self.known[k] = None;
                }
            }
            2..=4 => {
                if let Some((version, blocks)) = self.known[k] {
                    let block = self.dice.below(u64::from(blocks)) as u32;
                    let _: Option<Extent> = self.d.fill(key, version, block).ok();
                }
            }
            5..=11 => {
                if let Some((version, blocks)) = self.known[k] {
                    let block = self.dice.below(u64::from(blocks)) as u32;
                    self.look(version, block);
                }
            }
            _ => {
                if !self.d.s.store.at_rest() {
                    assert!(self.d.step());
                }
            }
        }
        self.d.poll();
        self.take_events();
    }

    /// A request for `block` of `version`: from memory, or from disk.
    fn look(&mut self, version: Version, block: u32) {
        if let Some(chunk) = self.d.s.find(version, block) {
            assert!(
                self.d.holds(chunk, version, block, WHOLE),
                "memory holds bytes that are not block {block} of {version:?}"
            );
            self.seen.found += 1;
            let _: bool = self.d.s.release(chunk);
        } else if let Ok(chunk) = self.d.read(version, block) {
            self.reading.push((chunk, version, block));
        }
    }

    fn finish(mut self) -> Seen {
        self.d.settle();
        self.take_events();
        assert!(self.reading.is_empty(), "a read without its event");
        assert!(self.d.s.held.is_empty());
        // What is left reads back as itself, or not at all.
        for k in 0..4 {
            let Some((version, blocks)) = self.known[k] else {
                continue;
            };
            for block in 0..blocks {
                self.look(version, block);
                self.d.settle();
                self.take_events();
            }
        }
        let c = self.d.io.disk_fault_counters();
        self.seen.faults = c.short_write()
            + c.torn_reported()
            + c.torn_silent()
            + c.lost_reported()
            + c.lost_silent()
            + c.misdirected_write()
            + c.read_error()
            + c.bit_flip();
        self.seen
    }
}

#[test]
fn whatever_a_drive_does_a_block_read_is_the_block_that_was_kept() {
    for (name, faults) in campaigns() {
        let mut total = Seen::default();
        for seed in 1..=12 {
            let mut run = Run::new(faults, seed);
            for _ in 0..400 {
                run.act();
            }
            let seen = run.finish();
            total.read += seen.read;
            total.refused += seen.refused;
            total.found += seen.found;
            total.faults += seen.faults;
        }
        // The workload reaches the disk tier, and the faults are there.
        assert!(total.read > 100, "{name}: {} blocks read", total.read);
        assert!(total.found > 200, "{name}: {} found", total.found);
        assert_eq!(
            total.faults > 10,
            name != "no fault",
            "{name}: {}",
            total.faults
        );
        println!(
            "{name}: {} faults, {} read, {} refused, {} found in memory",
            total.faults, total.read, total.refused, total.found
        );
    }
}
