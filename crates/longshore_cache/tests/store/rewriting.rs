// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The log rewritten while the store runs: past its bound a new one, of
//! what the tier keeps, takes its place; nothing waits for that; killed
//! at any point of it, or with any step of it failed, the next start has
//! every block.

use crate::deck::{self, Deck};
use crate::saving::{cached, WHOLE};
use crate::scripted::Scripted;
use crate::shelf;
use longshore_cache::store::{DiskState, StoreEvent, StoreSizes, Version};
use longshore_common::io::extents::Extent;
use longshore_common::sim::PlacedFault;

/// The length past which the log of these decks is rewritten.
const MOST: u64 = 600;

/// Four chunks in memory, eight on two drives, and a log rewritten past
/// `most` bytes.
fn sizes(most: u64) -> StoreSizes {
    deck::sizes(4, 8, (8, 2)).with_log().with_log_most(most)
}

/// A deck with the four blocks of `a` on disk; their version.
fn kept(most: u64) -> (Deck<Scripted>, Version) {
    let mut d = Deck::ready(sizes(most), Scripted::default());
    let v = d.s.learn("a", "etag-a", 4).unwrap();
    for block in 0..4 {
        let _: Extent = d.keep("a", v, block);
        d.demote(v, block);
    }
    assert_eq!(d.s.store.disk_blocks(), 4);
    let _: Vec<StoreEvent> = d.take();
    (d, v)
}

/// The object `b` changes, for the `round`th time, and its one block is
/// fetched and named a victim: the log hears of the new block, and that
/// the chunk of the one before is free. The version.
fn change(d: &mut Deck<Scripted>, round: u32) -> Version {
    let w = d.s.learn("b", &format!("e{round}"), 1).unwrap();
    let chunk = d.keep("b", w, 0);
    d.s.store.policy_mut().next = vec![d.s.number(chunk)];
    w
}

/// As [`change`], and the tier run to rest.
fn churn(d: &mut Deck<Scripted>, round: u32) -> Version {
    let w = change(d, round);
    d.demote(w, 0);
    w
}

/// The round of [`churn`] in which a deck of [`kept`] first rewrites its
/// log, and the ticks that round takes.
fn first_rewrite() -> (u32, usize) {
    let (mut d, _) = kept(MOST);
    for round in 0..64 {
        d.ticks = 1_000;
        let _: Version = churn(&mut d, round);
        if d.s.store.counts().log_rewrites() == 1 {
            return (round, 1_000 - d.ticks);
        }
    }
    panic!("a log that is never rewritten");
}

/// Whether the block of `b` the store has, if it has one, is the block
/// of the version it knows: `versions` are those of each round.
fn b_is_itself(d: &mut Deck<Scripted>, versions: &[Version]) -> bool {
    let Some(known) = d.s.store.known(shelf::path("b")) else {
        return true;
    };
    let (again, etag) = (known.version(), known.etag().to_vec());
    let round: usize = String::from_utf8(etag).unwrap()[1..].parse().unwrap();
    let chunk = match d.s.find(again, 0) {
        Some(chunk) => chunk,
        None => {
            let Ok(chunk) = d.read(again, 0) else {
                return true;
            };
            d.settle();
            if d.take() != [StoreEvent::Read { chunk, ok: true }] {
                return false;
            }
            chunk
        }
    };
    let itself = d.holds(chunk, versions[round], 0, WHOLE);
    let _: bool = d.s.release(chunk);
    itself
}

#[test]
fn a_log_that_has_grown_is_rewritten_to_what_the_tier_keeps() {
    let (mut d, v) = kept(MOST);
    let mut versions = Vec::new();
    let mut longest = 0;
    for round in 0..40 {
        versions.push(churn(&mut d, round));
        longest = longest.max(d.s.store.log_bytes());
    }
    let counts = d.s.store.counts();
    assert!(counts.log_rewrites() >= 3, "{counts:?}");
    assert_eq!(counts.log_rewrites_failed(), 0);
    // It never grew far past its bound, and is short again.
    assert!(longest < MOST + 200, "{longest} bytes");
    assert!(d.s.store.log_bytes() < MOST);
    assert_eq!(d.s.store.disk_state(), DiskState::Ready);
    // The new log says what the old one said of what is kept.
    let mut next = d.killed(sizes(MOST), Scripted::default());
    next.open();
    assert_eq!(next.s.store.disk_blocks(), 5);
    assert!(b_is_itself(&mut next, &versions));
    assert_eq!(cached(&mut next, v), [0, 1, 2, 3]);
}

#[test]
fn a_log_with_no_bound_is_never_rewritten() {
    let (mut d, _) = kept(0);
    for round in 0..40 {
        let _: Version = churn(&mut d, round);
    }
    assert_eq!(d.s.store.counts().log_rewrites(), 0);
    assert!(d.s.store.log_bytes() > 3 * MOST);
}

#[test]
fn nothing_waits_for_a_rewrite_of_the_log() {
    // The same work on two decks, one whose log is rewritten again and
    // again and one whose log is not: tick for tick they have the same
    // blocks in the same places, the same chunks free, and every read
    // ends at the same tick.
    let ((mut with, v), (mut without, _)) = (kept(MOST), kept(0));
    let mut reading: [Option<Extent>; 2] = [None; 2];
    for round in 0..60 {
        for (k, d) in [&mut with, &mut without].into_iter().enumerate() {
            let w = change(d, round);
            assert!(d.s.find(w, 0).is_some_and(|chunk| !d.s.release(chunk)));
            // Every free chunk taken and let go: the policy is asked,
            // and the victim sent on its way.
            let spare: Vec<Extent> = core::iter::from_fn(|| d.s.take()).collect();
            for chunk in spare {
                let _: bool = d.s.release(chunk);
            }
            if reading[k].is_none() {
                reading[k] = d.read(v, round % 4).ok();
            }
        }
        for tick in 0..3 {
            let mut seen = Vec::new();
            for (k, d) in [&mut with, &mut without].into_iter().enumerate() {
                d.poll();
                let _: bool = d.step();
                let events = d.take();
                if let (Some(chunk), [StoreEvent::Read { ok: true, .. }]) =
                    (reading[k], &events[..])
                {
                    let _: bool = d.s.release(chunk);
                    reading[k] = None;
                }
                let s = &d.s.store;
                seen.push((
                    s.memory_blocks(),
                    s.disk_blocks(),
                    d.s.x.free_count(),
                    events,
                ));
            }
            assert_eq!(seen[0], seen[1], "round {round}, tick {tick}");
        }
    }
    let counts = (with.s.store.counts(), without.s.store.counts());
    assert!(counts.0.log_rewrites() >= 3, "{:?}", counts.0);
    assert_eq!(counts.1.log_rewrites(), 0);
    assert_eq!(counts.0.demoted(), counts.1.demoted());
    assert_eq!(counts.0.disk_hits(), counts.1.disk_hits());
    assert!(counts.0.disk_hits() >= 20, "{:?}", counts.0);
    assert!(counts.0.demoted() >= 40, "{:?}", counts.0);
}

#[test]
fn a_kill_at_any_point_of_a_rewrite_loses_no_block() {
    let (round, ticks) = first_rewrite();
    assert!(round >= 4 && ticks >= 6, "round {round}, {ticks} ticks");
    for kill in 0..=ticks {
        let (mut d, v) = kept(MOST);
        let mut versions: Vec<Version> = (0..round).map(|r| churn(&mut d, r)).collect();
        d.ticks = kill;
        versions.push(churn(&mut d, round));
        let mut next = d.killed(sizes(MOST), Scripted::default());
        next.open();
        // The old log or the new: each names every block of `a`, and of
        // `b` the block it has as itself.
        assert!(b_is_itself(&mut next, &versions), "killed at {kill}");
        assert_eq!(cached(&mut next, v), [0, 1, 2, 3], "killed at {kill}");
    }
}

#[test]
fn a_step_of_a_rewrite_that_fails_leaves_the_log_in_use_and_it_is_tried_again() {
    let (round, _) = first_rewrite();
    let (mut failed, mut given_up, mut read_only, mut whole) = (0, 0, 0, 0);
    // Operations are numbered from the simulator's first: those before
    // the round of the rewrite are passed, and then come that round's.
    for failing in 1..2_000 {
        let (mut d, v) = kept(MOST);
        let mut versions: Vec<Version> = (0..round).map(|r| churn(&mut d, r)).collect();
        d.io.place_disk_fault(failing, PlacedFault::Fail);
        versions.push(churn(&mut d, round));
        if d.io.disk_fault_counters().placed_fail() == 0 {
            if failed == 0 {
                continue;
            }
            break;
        }
        failed += 1;
        assert!(d.s.store.at_rest(), "operation {failing}");
        let counts = d.s.store.counts();
        if d.s.store.disk_state() == DiskState::ReadOnly {
            // An append to the log in use failed: as ever.
            read_only += 1;
        } else if counts.log_rewrites_failed() == 1 {
            given_up += 1;
            assert_eq!(d.s.store.disk_state(), DiskState::Ready);
            assert_eq!(counts.log_rewrites(), 0, "operation {failing}");
            // The log that had grown is in use, and grows; when it has
            // grown some more, the next rewrite is whole.
            for more in 1..=12 {
                versions.push(churn(&mut d, round + more));
            }
            let after = d.s.store.counts();
            assert!(after.log_rewrites() >= 1, "operation {failing}");
            assert_eq!(after.log_rewrites_failed(), 1);
        } else {
            // The block's own write failed, and the log is no longer
            // for it; or what failed was nothing of the rewrite.
            whole += counts.log_rewrites();
        }
        let mut next = d.killed(sizes(MOST), Scripted::default());
        next.open();
        assert!(b_is_itself(&mut next, &versions), "operation {failing}");
        assert_eq!(cached(&mut next, v), [0, 1, 2, 3], "operation {failing}");
    }
    assert!(
        given_up >= 4 && read_only >= 1,
        "{given_up} given up, {read_only} read-only"
    );
    assert!(
        whole >= 1,
        "{whole} rewrites beside a fault of another kind"
    );
    println!(
        "{failed} operations failed: {given_up} given up, {read_only} read-only, {whole} whole"
    );
}

#[test]
fn a_planned_stop_that_begins_while_the_log_is_rewritten_waits_for_it() {
    let (round, ticks) = first_rewrite();
    let saving = |most| sizes(most).with_save();
    for begun in 0..=ticks {
        let mut d = Deck::ready(saving(MOST), Scripted::default());
        let v = d.s.learn("a", "etag-a", 4).unwrap();
        for block in 0..4 {
            let _: Extent = d.keep("a", v, block);
            d.demote(v, block);
        }
        for r in 0..round {
            let _: Version = churn(&mut d, r);
        }
        let _: Vec<StoreEvent> = d.take();
        d.ticks = begun;
        let _: Version = churn(&mut d, round);
        d.ticks = usize::MAX;
        assert_eq!(d.save(), Ok(()), "begun at {begun}");
        d.settle();
        let events = d.take();
        assert!(
            matches!(events[..], [StoreEvent::Saved { .. }]),
            "begun at {begun}: {events:?}"
        );
        // Whichever log the mark is in, the start after a reboot has
        // every block.
        let mut next = d.rebooted(saving(MOST), Scripted::default());
        next.open();
        assert_eq!(cached(&mut next, v), [0, 1, 2, 3], "begun at {begun}");
    }
}

#[test]
fn an_operation_that_fails_while_a_log_is_rewritten_under_load_loses_no_block() {
    // The object changes while the log is rewritten, so that records are
    // on their way to the old log, to both, and to the new one alone
    // when an operation fails: each operation in turn, in runs that
    // differ in the ticks between two changes and before the first.
    let (round, _) = first_rewrite();
    let (mut failed, mut given_up, mut read_only, mut whole) = (0, 0, 0, 0);
    for (every, first) in [(1, 0), (2, 1), (3, 2)] {
        let mut fired = false;
        for failing in 1..2_000 {
            let (mut d, v) = kept(MOST);
            let mut versions: Vec<Version> = (0..round).map(|r| churn(&mut d, r)).collect();
            d.io.place_disk_fault(failing, PlacedFault::Fail);
            for tick in 0..12 {
                if tick >= first && (tick - first) % every == 0 {
                    versions.push(change(&mut d, versions.len() as u32));
                    let spare: Vec<Extent> = core::iter::from_fn(|| d.s.take()).collect();
                    for chunk in spare {
                        let _: bool = d.s.release(chunk);
                    }
                }
                d.poll();
                let _: bool = d.step();
            }
            d.settle();
            if d.io.disk_fault_counters().placed_fail() == 0 {
                if fired {
                    break;
                }
                continue;
            }
            (fired, failed) = (true, failed + 1);
            let run = format!("a change every {every} ticks from {first}, operation {failing}");
            assert!(d.s.store.at_rest(), "{run}");
            let counts = d.s.store.counts();
            if d.s.store.disk_state() == DiskState::ReadOnly {
                read_only += 1;
            } else if counts.log_rewrites_failed() > 0 {
                given_up += 1;
            } else {
                whole += counts.log_rewrites();
            }
            let mut next = d.killed(sizes(MOST), Scripted::default());
            next.open();
            assert!(b_is_itself(&mut next, &versions), "{run}");
            assert_eq!(cached(&mut next, v), [0, 1, 2, 3], "{run}");
        }
    }
    println!(
        "{failed} operations failed: {given_up} given up, {read_only} read-only, {whole} whole"
    );
    assert!(failed >= 60, "{failed} operations failed");
    assert!(given_up >= 12 && read_only >= 12 && whole >= 12);
}
