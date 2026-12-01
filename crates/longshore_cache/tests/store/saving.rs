// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A planned stop: what is in memory is written to disk in the policy's
//! order, every file synced and the log marked; and the next start has it.

use crate::deck::{self, Deck, WRITES};
use crate::scripted::{Scripted, Told};
use crate::shelf::{self, BLOCK};
use longshore_cache::store::{DiskState, FileError, StoreError, StoreEvent, StoreSizes, Version};
use longshore_common::io::extents::Extent;
use longshore_common::sim::{DiskFaults, PlacedFault};

pub const WHOLE: usize = BLOCK as usize;

/// Four chunks in memory, eight on two drives, a log, and room kept for
/// a save.
pub fn sizes() -> StoreSizes {
    deck::sizes(4, 8, (8, 2)).with_log().with_save()
}

/// A deck with the four blocks of `a` in memory, in chunks 0 to 3 as
/// the policy numbers them; the version.
pub fn warm() -> (Deck<Scripted>, Version) {
    let mut d = Deck::ready(sizes(), Scripted::default());
    let v = d.s.learn("a", "etag-a", 4).unwrap();
    for block in 0..4 {
        let chunk = d.keep("a", v, block);
        assert_eq!(d.s.number(chunk), block + 3, "behind the log's three");
    }
    let _: Vec<Told> = d.s.store.policy_mut().take();
    (d, v)
}

/// The chunk block `block` of [`warm`] is in.
pub const fn chunk(block: u32) -> u32 {
    block + 3
}

/// The blocks of `a` the store that starts after a kill has, in memory
/// or on disk, each compared with what `v` wrote.
fn found(d: Deck<Scripted>, v: Version) -> Vec<u32> {
    let mut next = d.killed(sizes(), Scripted::default());
    next.open();
    cached(&mut next, v)
}

/// The blocks of `a` the store has, in memory or on disk, each compared
/// with what `v` wrote.
pub fn cached(next: &mut Deck<Scripted>, v: Version) -> Vec<u32> {
    let Some(again) = next.s.store.known(shelf::path("a")).map(|k| k.version()) else {
        return Vec::new();
    };
    let mut blocks = Vec::new();
    for block in 0..4 {
        let chunk = match next.s.find(again, block) {
            Some(chunk) => chunk,
            None => {
                let Ok(chunk) = next.read(again, block) else {
                    continue;
                };
                next.settle();
                let events = next.take();
                assert_eq!(
                    events,
                    [StoreEvent::Read { chunk, ok: true }],
                    "block {block}"
                );
                chunk
            }
        };
        assert!(next.holds(chunk, v, block, WHOLE), "block {block}");
        let _: bool = next.s.release(chunk);
        blocks.push(block);
    }
    blocks
}

#[test]
fn a_planned_stop_writes_what_is_in_memory_and_marks_the_log() {
    let (mut d, v) = warm();
    d.s.store.policy_mut().save_next = vec![chunk(2), chunk(0), chunk(3), chunk(1)];
    let before = d.s.store.log_bytes();
    assert_eq!(d.save(), Ok(()));
    assert!(!d.s.store.at_rest());
    assert_eq!(d.s.store.disk_state(), DiskState::Ready);
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Saved { blocks: 4 }]);
    assert_eq!(d.s.store.disk_state(), DiskState::Stopped);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 4));
    assert_eq!(d.s.store.counts().saved(), 4);
    assert_eq!(
        d.s.x.free_count(),
        4,
        "every chunk of the memory tier is free"
    );
    // Four blocks said to the log, the object they are of, and the mark.
    assert!(d.s.store.log_bytes() > before + 4 * 25 + 1);
    // Each left memory and came to disk.
    let told = d.s.store.policy_mut().take();
    let left = told.iter().filter(|t| matches!(t, Told::Leave(_))).count();
    let came = told
        .iter()
        .filter(|t| matches!(t, Told::DiskAdmit(_)))
        .count();
    assert_eq!((left, came), (4, 4));
    assert_eq!(found(d, v), [0, 1, 2, 3]);
}

#[test]
fn a_stop_whose_time_passes_keeps_what_the_policy_named_first() {
    let (mut d, v) = warm();
    d.s.store.policy_mut().save_next = vec![chunk(2), chunk(0), chunk(3), chunk(1)];
    assert_eq!(d.save(), Ok(()));
    // The tier writes two at once: two are on their way, and the time is
    // up before the other two are started.
    assert_eq!(WRITES, 2);
    d.s.store.end_save();
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Saved { blocks: 2 }]);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (2, 2));
    assert_eq!(d.s.store.disk_state(), DiskState::Stopped);
    // The two named first are the two the next start has.
    assert_eq!(found(d, v), [0, 2]);
}

#[test]
fn a_block_that_comes_while_the_stop_writes_is_saved_and_one_that_comes_after_is_not() {
    let (mut d, v) = warm();
    assert!(d.s.forget("a"));
    let w = d.s.learn("a", "etag-b", 4).unwrap();
    assert_ne!(w, v);
    let mut order: Vec<u32> = (0..3)
        .map(|block| {
            let kept = d.keep("a", w, block);
            d.s.number(kept)
        })
        .collect();
    let last = d.s.take().unwrap();
    order.push(d.s.number(last));
    d.s.store.policy_mut().save_next = order;
    assert_eq!(d.save(), Ok(()));
    // The stop is writing its first two: a fetch that ends now is kept,
    // and saved when the stop comes to it.
    let bytes = deck::pattern(w, 3, WHOLE);
    longshore_common::io::Io::buf(&mut d.io, last.buf())[..WHOLE].copy_from_slice(&bytes);
    assert_eq!(d.s.insert("a", w, 3, last), Ok(()));
    assert!(!d.s.release(last));
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Saved { blocks: 4 }]);
    // One that ends after the stop ran out of blocks is not kept.
    let late = d.s.take().unwrap();
    assert!(d.s.forget("a"));
    let u = d.s.learn("a", "etag-c", 1).unwrap();
    assert_eq!(d.s.insert("a", u, 0, late), Err(StoreError::Stopping));
    assert!(d.s.release(late));
}

#[test]
fn a_stop_that_has_run_out_of_blocks_keeps_none_that_comes() {
    let (mut d, v) = warm();
    // The policy names one block, and then none.
    d.s.store.policy_mut().save_next = vec![chunk(1)];
    assert!(d.s.forget("a"));
    let w = d.s.learn("a", "etag-b", 2).unwrap();
    assert_ne!(w, v);
    let _: Extent = d.keep("a", w, 0);
    let late = d.s.take().unwrap();
    assert_eq!(d.save(), Ok(()));
    assert_eq!(d.s.insert("a", w, 1, late), Err(StoreError::Stopping));
    assert!(d.s.release(late));
    d.settle();
    assert_eq!(
        d.take(),
        [StoreEvent::Saved { blocks: 0 }],
        "chunk 3 held nothing"
    );
}

#[test]
fn a_stop_with_nothing_in_memory_and_no_chunk_free_on_disk_ends() {
    // As many chunks on disk as in memory, and every block on disk: the
    // stop has nothing to write, and no chunk to wait for.
    let small = deck::sizes(4, 8, (4, 2)).with_log().with_save();
    let mut d = Deck::ready(small, Scripted::default());
    let v = d.s.learn("a", "etag-a", 4).unwrap();
    for block in 0..4 {
        let _: Extent = d.keep("a", v, block);
        d.demote(v, block);
    }
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 4));
    let _: Vec<StoreEvent> = d.take();
    assert_eq!(d.save(), Ok(()));
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Saved { blocks: 0 }]);
    assert_eq!(d.s.store.disk_state(), DiskState::Stopped);
    let mut next = d.rebooted(small, Scripted::default());
    next.open();
    assert_eq!(cached(&mut next, v), [0, 1, 2, 3]);
}

#[test]
fn a_stop_is_begun_once_by_a_store_that_keeps_room_for_it() {
    // No room kept; no disk tier at all; a tier that is not ready.
    let mut plain = Deck::ready(deck::sizes(4, 8, (8, 2)).with_log(), Scripted::default());
    assert_eq!(plain.save(), Err(StoreError::NoDisk));
    let mut none = Deck::closed(deck::sizes(4, 8, (8, 2)), Scripted::default(), 1);
    assert_eq!(none.save(), Err(StoreError::NoDisk));
    let mut closed = Deck::closed(sizes(), Scripted::default(), 1);
    assert_eq!(closed.save(), Err(StoreError::NoDisk));
    closed.s.store.end_save();
    assert!(closed.s.store.at_rest());
    // Begun, it is not begun again, under way or done.
    let (mut d, _) = warm();
    assert_eq!(d.save(), Ok(()));
    assert_eq!(d.save(), Err(StoreError::NoDisk));
    d.settle();
    assert_eq!(d.save(), Err(StoreError::NoDisk));
    assert_eq!(d.take(), [StoreEvent::Saved { blocks: 0 }]);
}

#[test]
fn nothing_is_written_once_a_stop_has_ended() {
    let (mut d, v) = warm();
    d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1)];
    assert_eq!(d.save(), Ok(()));
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Saved { blocks: 2 }]);
    let marked = d.s.store.log_bytes();
    // What it keeps on disk it still gives back, and leaves there.
    let (read, ok) = d.read_back(v, 0);
    assert!(ok && d.holds(read, v, 0, WHOLE));
    assert!(d.s.release(read));
    assert_eq!(d.s.store.disk_blocks(), 2);
    // A victim named for disk is dropped, and an object that goes takes
    // its blocks with it: the log, which ends in its mark, hears nothing.
    d.s.store.policy_mut().next = vec![chunk(2)];
    let taken: Vec<Extent> = (0..3).filter_map(|_| d.s.take()).collect();
    assert_eq!(d.s.find(v, 2), None, "dropped");
    for chunk in taken {
        assert!(d.s.release(chunk));
    }
    assert!(d.s.forget("a"));
    d.settle();
    assert!(d.s.store.at_rest());
    assert_eq!(d.s.store.log_bytes(), marked);
    assert!(d.take().is_empty());
    // The next start has what the log said when it was marked.
    assert_eq!(found(d, v), [0, 1]);
}

#[test]
fn a_sync_that_fails_ends_the_stop_with_no_mark() {
    let (mut d, v) = warm();
    d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
    d.io.set_disk_faults(DiskFaults::NONE.with_sync_fail(1_000_000));
    assert_eq!(d.save(), Ok(()));
    d.settle();
    let events = d.take();
    assert!(
        matches!(
            events[..],
            [StoreEvent::DiskReadOnly {
                why: FileError::SyncFailed { .. }
            }]
        ),
        "{events:?}"
    );
    assert_eq!(d.s.store.disk_state(), DiskState::ReadOnly);
    assert!(d.s.store.at_rest());
    // In this boot the log is as true as it was: the blocks are found.
    d.io.set_disk_faults(DiskFaults::NONE);
    assert_eq!(found(d, v), [0, 1, 2, 3]);
}

/// How many file operations a start on new files is.
fn start_ops() -> u64 {
    for n in 1..64 {
        let mut d = Deck::closed(sizes(), Scripted::default(), 1);
        d.io.place_disk_fault(n, PlacedFault::Fail);
        d.start_open().unwrap();
        d.settle();
        if d.io.disk_fault_counters().placed_fail() == 0 {
            return n - 1;
        }
    }
    panic!("a start that never ends");
}

#[test]
fn each_step_of_a_stop_that_fails_leaves_a_log_that_is_true() {
    let before = start_ops();
    let (mut saved, mut failed) = (0, 0);
    // Each operation of a stop, failed in turn: the writes of the four
    // blocks, the appends, the syncs, the directories, the mark.
    for failing in 1..64 {
        let (mut d, v) = warm();
        d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
        d.io.place_disk_fault(before + failing, PlacedFault::Fail);
        assert_eq!(d.save(), Ok(()));
        d.settle();
        let events = d.take();
        assert!(d.s.store.at_rest(), "operation {failing}");
        if d.io.disk_fault_counters().placed_fail() == 0 {
            // Past the stop's last operation: none of it failed.
            assert_eq!(events, [StoreEvent::Saved { blocks: 4 }]);
            assert!(failing > 20, "a stop of {failing} operations");
            break;
        }
        match events[..] {
            // A block whose write failed is dropped, and the stop goes on.
            [StoreEvent::Saved { blocks: 4 }] => saved += 1,
            [StoreEvent::DiskReadOnly { .. }] => failed += 1,
            ref other => panic!("operation {failing}: {other:?}"),
        }
        // Whatever the next start finds reads back as itself.
        let blocks = found(d, v);
        assert!(blocks.len() <= 4, "operation {failing}: {blocks:?}");
    }
    assert!(saved >= 4 && failed >= 8, "{saved} saved, {failed} failed");
}

#[test]
fn a_kill_at_any_point_of_a_stop_leaves_a_log_that_is_true() {
    let (mut whole, _) = warm();
    whole.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
    whole.ticks = 1_000;
    assert_eq!(whole.save(), Ok(()));
    whole.settle();
    let ticks = 1_000 - whole.ticks;
    assert!(ticks > 12, "{ticks} ticks to stop");
    let mut all = 0;
    for kill in 0..=ticks {
        let (mut d, v) = warm();
        d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
        d.ticks = kill;
        assert_eq!(d.save(), Ok(()));
        d.settle();
        // What was written and said to the log is found, each as itself.
        let blocks = found(d, v);
        all += blocks.len();
        if kill == ticks {
            assert_eq!(blocks, [0, 1, 2, 3]);
        }
    }
    assert!(all > 2 * ticks, "{all} blocks over {ticks} kills");
}

#[test]
fn a_stop_leaves_its_files_and_their_names_on_the_drives() {
    // A power loss, and a start that is told it is the same boot, so
    // that it takes the log back if it finds it whole: after a planned
    // stop it does, every block; without one, the files' names are gone,
    // and what was written and not synced with them.
    for stopped in [true, false] {
        let (mut d, v) = warm();
        d.s.store.policy_mut().save_next = vec![chunk(0), chunk(1), chunk(2), chunk(3)];
        if stopped {
            assert_eq!(d.save(), Ok(()));
            d.settle();
            assert_eq!(d.take(), [StoreEvent::Saved { blocks: 4 }]);
        } else {
            for block in 0..4 {
                d.demote(v, block);
            }
            assert_eq!(d.s.store.disk_blocks(), 4);
        }
        let boot = d.boot;
        let mut next = d.rebooted(sizes(), Scripted::default());
        next.boot = boot;
        next.open();
        let kept = cached(&mut next, v);
        let all: &[u32] = if stopped { &[0, 1, 2, 3] } else { &[] };
        assert_eq!(kept, all, "stopped: {stopped}");
    }
}
