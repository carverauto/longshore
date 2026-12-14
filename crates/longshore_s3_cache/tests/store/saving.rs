// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A planned stop: what is in memory is written to disk in the policy's
//! order, every file synced and the log marked; and the next start has it.

use crate::deck::{self, Deck, WRITES};
use crate::scripted::{Scripted, Told};
use crate::shelf::{self, BLOCK};
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_s3_cache::store::{DiskState, StoreError, StoreEvent, StoreSizes, Version};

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
pub fn found(d: Deck<Scripted>, v: Version) -> Vec<u32> {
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
    let appended = d.s.store.counts().log_appends();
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
    // Its entries: that a stop begins, the object, the four blocks it
    // wrote, and the mark; each record eight bytes more. The blocks are
    // said in as many records as their writes ended apart, and the mark
    // in one of its own, which the stop appends.
    let object = 20 + "etag-a".len() as u64 + 1;
    let entries = 1 + object + 4 * 25 + 1;
    let records = d.s.store.counts().log_appends() - appended + 1;
    assert!((4..=6).contains(&records), "{records} records");
    assert_eq!(d.s.store.log_bytes(), before + entries + 8 * records);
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
    d.io.buf(last.buf())[..WHOLE].copy_from_slice(&bytes);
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
fn a_stop_waits_for_the_chunks_the_log_has_still_to_be_told_are_free() {
    // Every chunk on disk keeps a block of an object that goes, and the
    // log has not been told yet that they are free, when four blocks of
    // another are in memory and a stop begins. The stop names a block
    // only when a chunk is free for it: none is given up.
    let small = deck::sizes(4, 8, (4, 2)).with_log().with_save();
    let mut d = Deck::ready(small, Scripted::default());
    let gone = d.s.learn("z", "etag-z", 4).unwrap();
    for block in 0..4 {
        let _: Extent = d.keep("z", gone, block);
        d.demote(gone, block);
    }
    assert!(d.s.forget("z"));
    let v = d.s.learn("a", "etag-a", 4).unwrap();
    let order: Vec<u32> = (0..4)
        .map(|block| {
            let kept = d.keep("a", v, block);
            d.s.number(kept)
        })
        .collect();
    d.s.store.policy_mut().save_next = order;
    let _: Vec<StoreEvent> = d.take();
    assert_eq!(d.save(), Ok(()));
    assert_eq!(d.s.store.memory_blocks(), 4, "none is on its way yet");
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Saved { blocks: 4 }]);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 4));
    assert_eq!(d.s.store.counts().saved(), 4);
    let mut next = d.rebooted(small, Scripted::default());
    next.open();
    assert_eq!(cached(&mut next, v), [0, 1, 2, 3]);
}

#[test]
fn a_block_whose_write_has_ended_is_owed_to_the_log_until_the_store_is_polled() {
    let (mut d, v) = warm();
    let chunk = d.s.find(v, 0).unwrap();
    assert!(!d.s.release(chunk));
    d.s.store.policy_mut().next = vec![d.s.number(chunk)];
    let spare = d.s.take();
    d.poll();
    assert!(!d.s.store.at_rest(), "its write is in flight");
    // The write ends, and nothing else has happened: the log is owed
    // the block, though nothing is in flight.
    d.io.tick(true, &mut d.out).unwrap();
    while let Some(c) = d.out.pop() {
        assert!(d.s.store.on_completion(&mut d.io, &mut d.s.x, c));
    }
    assert_eq!(d.s.store.disk_blocks(), 1);
    assert!(!d.s.store.at_rest(), "the log has not heard of it");
    d.settle();
    assert!(d.s.store.at_rest());
    assert!(spare.is_none_or(|taken| d.s.release(taken)));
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
