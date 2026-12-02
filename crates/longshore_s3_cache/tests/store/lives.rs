// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The rig of the campaign in `cycles`: lives of a cache, one after
//! another on the same drives. Each is a run
//! of fills, reads, changes and evictions that ends in a planned stop, a
//! planned stop cut short, a kill or a power loss, and is followed by a
//! start in the same boot or the next, which may itself be cut short.
//! On drives that work, and on drives that have every fault at a rate.
//!
//! Whatever came before a start, a block the tier says it read is that
//! block's bytes, a block found in memory is too, and the books agree
//! after every step. On drives that work, a block a start names is
//! there, and what a stop that ended left on disk the start after it has.

use crate::deck::{self, Deck};
use crate::drives::{Dice, Eager};
use crate::shelf::{self, BLOCK};
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_common::sim::DiskFaults;
use longshore_s3_cache::store::{Clock, DiskState, StoreEvent, StoreSizes, Version};

const WHOLE: usize = BLOCK as usize;
const KEYS: [&str; 3] = ["a", "b", "c"];

/// Four chunks in memory, six on two drives, a log, and room kept for a
/// save.
fn sizes() -> StoreSizes {
    // A log this short is rewritten many times a life: a life ends, and
    // a drive fails, at every point of that too.
    deck::sizes(4, 4, (6, 2))
        .with_log()
        .with_log_most(150)
        .with_save()
}

fn policy() -> Eager {
    Eager::new(Clock::with_disk(6, 6))
}

/// How a life ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    /// A planned stop, run to its end; then the same boot, or the next.
    Stop,
    StopReboot,
    /// A planned stop cut short by a kill, or by a power loss.
    StopKilled,
    StopLost,
    Kill,
    PowerLoss,
}

pub const ENDS: [End; 6] = [
    End::Stop,
    End::StopReboot,
    End::StopKilled,
    End::StopLost,
    End::Kill,
    End::PowerLoss,
];

/// What a campaign counts.
#[derive(Default, Debug)]
pub struct Tally {
    /// Stops that ended with their mark.
    pub marked: u64,
    /// Starts that had blocks from the life before, and starts that had
    /// none.
    pub warm: u64,
    pub cold: u64,
    /// Blocks a start read back into memory on its own.
    pub reloaded: u64,
    /// Times a log was rewritten while its store ran, and rewrites that
    /// were given up.
    pub rewrites: u64,
    pub rewrites_failed: u64,
    /// Blocks read from disk and found to be theirs, reads the tier said
    /// gave nothing, and blocks found in memory.
    pub read: u64,
    pub refused: u64,
    pub found: u64,
    /// Starts cut short, and tiers that went off or read-only.
    pub cut: u64,
    pub off: u64,
    pub faults: u64,
}

/// The bytes of block `block` of object `k` at ETag number `etag`: what
/// the origin has, whichever start of the store asks.
fn bytes(k: usize, etag: u8, block: u32) -> Vec<u8> {
    let seed = (k as u64 + 1) * 1_000 + u64::from(etag) * 100 + u64::from(block);
    deck::bytes_of(seed, WHOLE)
}

/// Lives on drives with `faults`, from `seed`.
pub struct Lives {
    d: Deck<Eager>,
    dice: Dice,
    faults: DiskFaults,
    /// What the origin says of each object: the number of its ETag and
    /// how many blocks it has.
    truth: [Option<(u8, u32)>; 3],
    /// Reads in flight: the chunk, and the block it is to hold. The last
    /// field: started with nothing else in flight on drives that work,
    /// so that it must end well.
    reading: Vec<(Extent, (usize, u8, u32), bool)>,
    /// What a stop that ended left on disk, for the start after it.
    promised: Option<usize>,
    tally: Tally,
}

impl Lives {
    pub fn new(faults: DiskFaults, seed: u64) -> Lives {
        let d = Deck::closed(sizes(), policy(), seed);
        let mut lives = Lives {
            d,
            dice: Dice::new(seed * 2 + 1),
            faults,
            truth: [None; 3],
            reading: Vec::new(),
            promised: None,
            tally: Tally::default(),
        };
        lives.d.io.set_disk_faults(faults);
        lives.start(false);
        lives
    }

    fn sound(&self) -> bool {
        self.faults == DiskFaults::NONE
    }

    /// Open the files and run the start, all of it or, `cut`, a part.
    fn start(&mut self, cut: bool) {
        if cut {
            self.d.ticks = self.dice.below(24) as usize;
            self.tally.cut += 1;
        }
        self.d.start_open().unwrap();
        self.d.settle();
        self.take_events();
        // A start cut short is not asked anything: its process is gone.
        if cut || self.d.s.store.disk_state() != DiskState::Ready {
            return;
        }
        let kept = self.d.s.store.memory_blocks() + self.d.s.store.disk_blocks();
        if kept > 0 {
            self.tally.warm += 1;
        } else {
            self.tally.cold += 1;
        }
        self.tally.reloaded += self.d.s.store.counts().reloaded();
        self.check(kept);
    }

    /// Every block the store names, asked for with nothing else in
    /// flight: its bytes, or on drives with faults none.
    fn check(&mut self, kept: usize) {
        let mut found = 0;
        for (k, key) in KEYS.iter().enumerate() {
            let known = self.d.s.store.known(shelf::path(key));
            let Some((version, etag, size)) = known.map(|n| (n.version(), n.etag()[0], n.size()))
            else {
                continue;
            };
            for block in 0..(size / u64::from(BLOCK)) as u32 {
                // A read that finds no chunk free is asked again when
                // the victims it made have gone to disk.
                for _ in 0..4 {
                    let before = (self.tally.read + self.tally.found, self.tally.refused);
                    self.look((k, etag - b'0', block), version, true);
                    self.d.settle();
                    self.take_events();
                    let after = (self.tally.read + self.tally.found, self.tally.refused);
                    found += (after.0 - before.0) as usize;
                    if after != before {
                        break;
                    }
                }
            }
        }
        if self.sound() {
            assert_eq!(found, kept, "a start names blocks it does not have");
            if let Some(promised) = self.promised.take() {
                assert_eq!(found, promised, "a stop's blocks the start has not");
            }
        }
        self.promised = None;
    }

    /// Every read that ended: its chunk holds its block, or the tier said
    /// it does not. What else the tier reports is counted.
    fn take_events(&mut self) {
        for event in self.d.take() {
            let (chunk, ok) = match event {
                StoreEvent::Read { chunk, ok } => (chunk, ok),
                StoreEvent::Saved { .. } => {
                    self.tally.marked += 1;
                    self.promised = Some(self.d.s.store.disk_blocks());
                    continue;
                }
                StoreEvent::DiskOff { .. } | StoreEvent::DiskReadOnly { .. } => {
                    assert!(!self.sound(), "{event:?} on drives that work");
                    self.tally.off += 1;
                    continue;
                }
                StoreEvent::DiskReady => continue,
            };
            let mut at = 0;
            while at < self.reading.len() {
                let (of, (k, etag, block), last) = self.reading[at];
                if of != chunk {
                    at += 1;
                    continue;
                }
                let _: (Extent, (usize, u8, u32), bool) = self.reading.remove(at);
                if ok {
                    assert!(
                        self.d.io.buf(chunk.buf())[..WHOLE] == bytes(k, etag, block)[..],
                        "a read gave bytes that are not block {block} of {} at {etag}",
                        KEYS[k]
                    );
                    self.tally.read += 1;
                } else {
                    assert!(!(last && self.sound()), "a block the store named is gone");
                    self.tally.refused += 1;
                }
                let _: bool = self.d.s.release(chunk);
            }
        }
    }

    /// The version of object `k` as the origin describes it now.
    fn version(&mut self, k: usize) -> Option<(Version, u8, u32)> {
        let (etag, blocks) = self.truth[k]?;
        let version = self
            .d
            .s
            .learn(KEYS[k], &etag.to_string(), u64::from(blocks));
        version.ok().map(|v| (v, etag, blocks))
    }

    /// A request for a block: from memory, or from disk.
    fn look(&mut self, (k, etag, block): (usize, u8, u32), version: Version, last: bool) {
        if let Some(chunk) = self.d.s.find(version, block) {
            assert!(
                self.d.io.buf(chunk.buf())[..WHOLE] == bytes(k, etag, block)[..],
                "memory holds bytes that are not block {block} of {} at {etag}",
                KEYS[k]
            );
            self.tally.found += 1;
            let _: bool = self.d.s.release(chunk);
        } else if let Ok(chunk) = self.d.read(version, block) {
            self.reading.push((chunk, (k, etag, block), last));
        }
    }

    /// A fetch of a block the store has not.
    fn fill(&mut self, (k, etag, block): (usize, u8, u32), version: Version) {
        if self.d.s.has(version, block) {
            return;
        }
        let Some(chunk) = self.d.s.take() else {
            return;
        };
        self.d.io.buf(chunk.buf())[..WHOLE].copy_from_slice(&bytes(k, etag, block));
        let _: Option<()> = self.d.s.insert(KEYS[k], version, block, chunk).ok();
        let _: bool = self.d.s.release(chunk);
    }

    pub fn act(&mut self) {
        let k = self.dice.below(3) as usize;
        match self.dice.below(16) {
            0 => {
                let blocks = 1 + self.dice.below(3) as u32;
                self.truth[k] = Some((self.dice.below(2) as u8, blocks));
                let _: Option<(Version, u8, u32)> = self.version(k);
            }
            1 => {
                if self.dice.below(4) == 0 {
                    self.truth[k] = None;
                    let _: bool = self.d.s.forget(KEYS[k]);
                }
            }
            2..=5 => {
                if let Some((version, etag, blocks)) = self.version(k) {
                    let block = self.dice.below(u64::from(blocks)) as u32;
                    self.fill((k, etag, block), version);
                }
            }
            6..=11 => {
                if let Some((version, etag, blocks)) = self.version(k) {
                    let block = self.dice.below(u64::from(blocks)) as u32;
                    self.look((k, etag, block), version, false);
                }
            }
            _ => {
                if !self.d.s.store.at_rest() {
                    let _: bool = self.d.step();
                }
            }
        }
        self.d.poll();
        self.take_events();
    }

    /// What the store of this life counted, before it is gone.
    fn count(&mut self) {
        let counts = self.d.s.store.counts();
        self.tally.rewrites += counts.log_rewrites();
        self.tally.rewrites_failed += counts.log_rewrites_failed();
    }

    /// The life ends as `end` says, and the next begins.
    pub fn end(mut self, end: End) -> Lives {
        self.count();
        let stops = !matches!(end, End::Kill | End::PowerLoss);
        if matches!(end, End::StopKilled | End::StopLost) {
            self.d.ticks = self.dice.below(40) as usize;
        }
        if stops && self.d.save().is_ok() {
            self.d.settle();
            self.take_events();
        }
        let power = matches!(end, End::StopReboot | End::StopLost | End::PowerLoss);
        // What a stop promised, it promised the start that follows it.
        let promised = self
            .promised
            .filter(|_| matches!(end, End::Stop | End::StopReboot));
        for (chunk, ..) in core::mem::take(&mut self.reading) {
            let _: bool = self.d.s.release(chunk);
        }
        let d = if power {
            self.d.rebooted(sizes(), policy())
        } else {
            self.d.killed(sizes(), policy())
        };
        let mut next = Lives {
            d,
            dice: self.dice,
            faults: self.faults,
            truth: self.truth,
            reading: Vec::new(),
            promised,
            tally: self.tally,
        };
        // One start in four is itself cut short, and another follows it.
        let cut = next.dice.below(4) == 0;
        next.start(cut);
        if cut {
            let lost = next.dice.below(2) == 0;
            let again = if lost {
                next.d.rebooted(sizes(), policy())
            } else {
                next.d.killed(sizes(), policy())
            };
            next.d = again;
            next.promised = None;
            next.start(false);
        }
        next
    }

    pub fn finish(mut self) -> Tally {
        self.d.settle();
        self.take_events();
        self.count();
        assert!(self.reading.is_empty(), "a read without its event");
        let c = self.d.io.disk_fault_counters();
        self.tally.faults = c.short_write()
            + c.torn_reported()
            + c.torn_silent()
            + c.lost_reported()
            + c.lost_silent()
            + c.misdirected_write()
            + c.read_error()
            + c.bit_flip()
            + c.sync_fail();
        self.tally
    }
}
