// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Kills: the process ends at every point of a run that fills, evicts,
//! promotes and changes what the disk tier keeps, and at every point of
//! the start that follows. Whenever it ends, the store that starts next
//! finds in every chunk its log names the block the log names for it.

use crate::deck::{self, Deck};
use crate::scripted::Scripted;
use crate::shelf::{self, BLOCK};
use longshore_common::io::extents::Extent;
use longshore_s3_cache::store::{StoreEvent, StoreSizes, Version};
use std::collections::HashMap;

const WHOLE: usize = BLOCK as usize;
const KEYS: [&str; 3] = ["a", "b", "c"];

/// Four chunks in memory and four on two drives, so that every chunk of
/// the disk tier is written more than once; and a log.
pub fn sizes() -> StoreSizes {
    deck::sizes(4, 8, (4, 2)).with_log()
}

/// One thing a run does.
#[derive(Clone, Copy)]
enum Act {
    /// The origin says the object is so many blocks at this ETag.
    Learn(&'static str, &'static str, u64),
    /// Fetch a block and send it to disk, the policy giving up this disk
    /// chunk if the tier is full.
    ToDisk(&'static str, u32, Option<u32>),
    /// Read a block from disk, the policy moving it back to memory.
    Promote(&'static str, u32),
    Forget(&'static str),
}

/// A run that writes each disk chunk more than once: blocks go to disk,
/// are given up for others, move back to memory, and go with their
/// object when it changes or is forgotten.
const RUN: [Act; 19] = [
    Act::Learn("a", "a1", 3),
    Act::ToDisk("a", 0, None),
    Act::ToDisk("a", 1, None),
    Act::ToDisk("a", 2, None),
    Act::Learn("b", "b1", 2),
    Act::ToDisk("b", 0, None),
    Act::ToDisk("b", 1, Some(0)),
    Act::Promote("a", 1),
    Act::Learn("a", "a2", 2),
    Act::ToDisk("a", 0, None),
    Act::ToDisk("a", 1, None),
    Act::Forget("b"),
    Act::Learn("c", "c1", 3),
    Act::ToDisk("c", 0, None),
    Act::ToDisk("c", 1, None),
    Act::ToDisk("c", 2, Some(1)),
    Act::Promote("c", 0),
    Act::ToDisk("c", 0, None),
    Act::Learn("b", "b2", 1),
];

/// Every version a run named: the object and ETag it was of. A block's
/// bytes say which version and number it is.
#[derive(Default)]
pub struct Truth(HashMap<(&'static str, String), Version>);

/// Do the acts of [`RUN`] until the deck has no tick left.
pub fn run(d: &mut Deck<Scripted>, truth: &mut Truth) {
    let mut now: HashMap<&str, Version> = HashMap::new();
    for act in RUN {
        if d.ticks == 0 {
            return;
        }
        match act {
            Act::Learn(key, etag, blocks) => {
                let version = d.s.learn(key, etag, blocks).unwrap();
                let _: Option<Version> = truth.0.insert((key, etag.to_string()), version);
                let _: Option<Version> = now.insert(key, version);
            }
            Act::ToDisk(key, block, give_up) => {
                let _: Option<Extent> = d.fill(key, now[key], block).ok();
                d.s.store.policy_mut().disk_next = give_up.into_iter().collect();
                d.demote(now[key], block);
            }
            Act::Promote(key, block) => {
                d.s.store.policy_mut().promote = true;
                let reading = d.read(now[key], block);
                d.settle();
                d.s.store.policy_mut().promote = false;
                let _: Vec<StoreEvent> = d.take();
                if let Ok(chunk) = reading {
                    let _: bool = d.s.release(chunk);
                }
            }
            Act::Forget(key) => {
                let _: bool = d.s.forget(key);
            }
        }
    }
}

/// Read every block the store keeps on disk: each must be read well, and
/// be the block of the version its object had when it was written. How
/// many there were.
pub fn check(d: &mut Deck<Scripted>, truth: &Truth) -> usize {
    let mut found = 0;
    for key in KEYS {
        let Some(known) = d.s.store.known(shelf::path(key)) else {
            continue;
        };
        let etag = String::from_utf8(known.etag().to_vec()).unwrap();
        let (now, blocks) = (known.version(), known.size() / u64::from(BLOCK));
        let then = truth.0[&(key, etag)];
        for block in 0..blocks as u32 {
            let Ok(chunk) = d.read(now, block) else {
                continue;
            };
            d.settle();
            assert_eq!(
                d.take(),
                [StoreEvent::Read { chunk, ok: true }],
                "block {block} of {key}: the log named a chunk that does not hold it"
            );
            assert!(d.holds(chunk, then, block, WHOLE), "block {block} of {key}");
            assert!(d.s.release(chunk));
            found += 1;
        }
    }
    assert_eq!(found, d.s.store.disk_blocks(), "a block of no object known");
    found
}

/// A deck whose tier is ready, with as many ticks left as `ticks`.
fn started(ticks: usize) -> Deck<Scripted> {
    let mut d = Deck::ready(sizes(), Scripted::default());
    d.ticks = ticks;
    d
}

/// The process killed and started again, the tier of the new start run
/// until it is ready or `ticks` are spent.
fn again(d: Deck<Scripted>, ticks: usize) -> Deck<Scripted> {
    let mut next = d.killed(sizes(), Scripted::default());
    next.ticks = ticks;
    next.open();
    next
}

#[test]
fn a_whole_run_leaves_its_blocks_to_the_next_start() {
    let mut d = started(usize::MAX);
    let mut truth = Truth::default();
    run(&mut d, &mut truth);
    let kept = d.s.store.disk_blocks();
    assert!(kept >= 3, "{kept} blocks on disk at the end of the run");
    let mut next = again(d, usize::MAX);
    assert_eq!(check(&mut next, &truth), kept);
}

#[test]
fn a_kill_at_any_point_of_a_run_leaves_a_log_that_is_true() {
    let mut whole = started(usize::MAX);
    run(&mut whole, &mut Truth::default());
    let ticks = usize::MAX - whole.ticks;
    assert!(ticks > 20, "{ticks} ticks");
    let mut found = 0;
    for kill in 0..=ticks {
        let mut d = started(kill);
        let mut truth = Truth::default();
        run(&mut d, &mut truth);
        let mut next = again(d, usize::MAX);
        found += check(&mut next, &truth);
    }
    assert!(found > ticks, "{found} blocks found over {ticks} kills");
}

#[test]
fn a_kill_at_any_point_of_a_start_loses_nothing_the_log_held() {
    let ready = |d: &Deck<Scripted>| usize::MAX - d.ticks;
    let mut first = started(usize::MAX);
    run(&mut first, &mut Truth::default());
    let kept = first.s.store.disk_blocks();
    let ticks = ready(&again(first, usize::MAX));
    assert!(ticks > 8, "{ticks} ticks to take the log back");
    for kill in 0..=ticks {
        let mut d = started(usize::MAX);
        let mut said = Truth::default();
        run(&mut d, &mut said);
        // Killed while it takes the log back and writes its own; then a
        // start that is left to finish.
        let half = again(d, kill);
        let mut next = again(half, usize::MAX);
        assert_eq!(check(&mut next, &said), kept, "killed after {kill} ticks");
    }
}

#[test]
fn a_start_after_a_start_finds_what_the_first_run_left() {
    let mut d = started(usize::MAX);
    let mut truth = Truth::default();
    run(&mut d, &mut truth);
    let kept = d.s.store.disk_blocks();
    for _ in 0..3 {
        d = again(d, usize::MAX);
        assert_eq!(check(&mut d, &truth), kept);
    }
}
