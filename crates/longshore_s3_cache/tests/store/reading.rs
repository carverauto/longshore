// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reading the disk tier: one read a block into a chunk, checked, and the
//! block moved back to memory when the policy says so.

use crate::deck::{self, pattern, Deck, READS};
use crate::scripted::{Scripted, Told};
use crate::shelf::BLOCK;
use longshore_common::io::extents::Extent;
use longshore_common::io::Io;
use longshore_common::sim::{DiskFaults, PlacedFault};
use longshore_s3_cache::store::{Clock, StoreError, StoreEvent, Version, BLOCKS_MOST};

const WHOLE: usize = BLOCK as usize;

/// What the policy was told since the last look.
fn told(d: &mut Deck<Scripted>) -> Vec<Told> {
    d.s.store.policy_mut().take()
}

/// A deck of `memory` chunks whose disk tier of eight keeps the first
/// `blocks` blocks of an object, none of them in memory; its version.
fn on_disk(memory: u32, blocks: u32) -> (Deck<Scripted>, Version) {
    let mut d = Deck::ready(deck::sizes(memory, 8, (8, 1)), Scripted::default());
    let v = d.s.learn("a", "e", 8).unwrap();
    for block in 0..blocks {
        let _: Extent = d.keep("a", v, block);
        d.demote(v, block);
    }
    assert_eq!(
        (d.s.store.memory_blocks(), d.s.store.disk_blocks()),
        (0, blocks as usize)
    );
    let _: Vec<Told> = told(&mut d);
    (d, v)
}

#[test]
fn a_block_on_disk_is_read_into_a_chunk_and_stays_on_disk() {
    let (mut d, v) = on_disk(2, 1);
    let chunk = d.read(v, 0).unwrap();
    assert!(!d.s.store.at_rest(), "a read is in flight");
    assert!(d.take().is_empty(), "nothing to report yet");
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Read { chunk, ok: true }]);
    assert!(d.holds(chunk, v, 0, WHOLE));
    assert_eq!(told(&mut d), [Told::DiskHit(0)]);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 1));
    assert_eq!(d.s.find(v, 0), None, "it was read, not moved");
    assert!(d.s.release(chunk), "the chunk was the reader's alone");
    // And it is read again as it was the first time.
    let (again, ok) = d.read_back(v, 0);
    assert!(ok && d.holds(again, v, 0, WHOLE));
}

#[test]
fn a_block_the_policy_promotes_moves_into_the_chunk_it_was_read_into() {
    let (mut d, v) = on_disk(2, 1);
    d.s.store.policy_mut().promote = true;
    let (chunk, ok) = d.read_back(v, 0);
    assert!(ok && d.holds(chunk, v, 0, WHOLE));
    let at = d.s.number(chunk);
    assert_eq!(
        told(&mut d),
        [
            Told::DiskHit(0),
            Told::DiskLeave(0),
            Told::Admit(at),
            Told::Hit(at)
        ]
    );
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (1, 0));
    assert!(!d.s.release(chunk), "the store holds it now");
    assert_eq!(d.s.find(v, 0), Some(chunk));
    assert!(!d.s.release(chunk));
    assert_eq!(
        d.read(v, 0),
        Err(StoreError::NotOnDisk),
        "one tier, never both"
    );
    // Its disk chunk is free: the next victim is written into it.
    let _: Vec<Told> = told(&mut d);
    d.demote(v, 0);
    assert!(told(&mut d).contains(&Told::DiskAdmit(0)));
}

#[test]
fn only_a_block_on_disk_is_read_from_disk() {
    let (mut d, v) = on_disk(2, 1);
    let _: Extent = d.keep("a", v, 1);
    assert_eq!(d.read(v, 1), Err(StoreError::NotOnDisk), "in memory");
    assert_eq!(d.read(v, 2), Err(StoreError::NotOnDisk), "not cached");
    // A block number no object has: one past the highest would, in a
    // key, name block 0 of the next version, which is on disk here.
    let w = d.s.learn("b", "e", 1).unwrap();
    assert_eq!(w.get(), v.get() + 1);
    let _: Extent = d.keep("b", w, 0);
    d.demote(w, 0);
    let past = u32::try_from(BLOCKS_MOST).unwrap();
    for block in [past, past + 1, u32::MAX] {
        assert_eq!(d.read(v, block), Err(StoreError::NotOnDisk));
        assert_eq!(d.read(w, block), Err(StoreError::NotOnDisk));
    }
    assert!(d.s.store.at_rest(), "no read was started");
}

#[test]
fn a_block_being_read_is_not_read_twice() {
    let (mut d, v) = on_disk(4, 1);
    let chunk = d.read(v, 0).unwrap();
    assert_eq!(d.read(v, 0), Ok(chunk), "the chunk of the read in flight");
    // Each caller holds it, and the files do while they read.
    assert_eq!(d.s.x.holds(chunk), Some(3));
    assert_eq!(d.s.x.free_count(), 3, "one chunk for both");
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Read { chunk, ok: true }]);
    assert_eq!(told(&mut d), [Told::DiskHit(0)], "read once");
    assert!(!d.s.release(chunk));
    assert!(d.s.release(chunk));
}

#[test]
fn no_more_reads_are_open_than_the_tier_was_planned_for() {
    let (mut d, v) = on_disk(8, 5);
    d.take_events = false;
    let mut chunks = Vec::new();
    for block in 0..READS {
        chunks.push(d.read(v, block).unwrap());
    }
    assert_eq!(d.read(v, READS), Err(StoreError::Busy));
    assert_eq!(d.s.x.free_count(), 4, "and no chunk was kept for it");
    // A read is open until its event is taken.
    d.settle();
    assert_eq!(d.read(v, READS), Err(StoreError::Busy));
    let Some(StoreEvent::Read { chunk, ok: true }) = d.s.store.next_event() else {
        panic!("a read that ended well");
    };
    assert!(chunks.contains(&chunk));
    let fifth = d.read(v, READS).unwrap();
    assert_eq!(d.read(v, 0), Err(StoreError::Busy));
    d.take_events = true;
    d.settle();
    assert_eq!(d.take().len(), 4);
    assert!(d.holds(fifth, v, READS, WHOLE));
}

#[test]
fn a_read_with_no_chunk_to_read_into_is_refused() {
    let (mut d, v) = on_disk(2, 1);
    let held = [d.s.take().unwrap(), d.s.take().unwrap()];
    assert_eq!(d.read(v, 0), Err(StoreError::Full));
    assert!(d.s.store.at_rest());
    assert!(d.s.release(held[0]));
    let (chunk, ok) = d.read_back(v, 0);
    assert!(ok && chunk.buf() == held[0].buf());
}

#[test]
fn a_read_that_fails_drops_the_block_and_leaves_the_chunk_to_its_reader() {
    let (mut d, v) = on_disk(2, 1);
    // The fourth operation: after the open, the reserve and the write.
    d.io.place_disk_fault(4, PlacedFault::Fail);
    let (chunk, ok) = d.read_back(v, 0);
    assert!(!ok);
    assert_eq!(
        told(&mut d),
        [Told::DiskLeave(0)],
        "not a read of the block"
    );
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 0));
    assert_eq!(d.read(v, 0), Err(StoreError::NotOnDisk));
    // The reader fetches the block from the origin into the same chunk.
    d.io.buf(chunk.buf())[..WHOLE].copy_from_slice(&pattern(v, 0, WHOLE));
    assert_eq!(d.s.insert("a", v, 0, chunk), Ok(()));
    assert_eq!(d.s.find(v, 0), Some(chunk));
    // And the disk chunk is free again.
    d.s.store.policy_mut().promote = false;
    let _: Vec<Told> = told(&mut d);
    assert!(!d.s.release(chunk) && !d.s.release(chunk));
    d.demote(v, 0);
    assert!(told(&mut d).contains(&Told::DiskAdmit(0)));
}

#[test]
fn a_write_that_went_wrong_unseen_is_found_when_the_block_is_read() {
    let silent = [
        PlacedFault::TornSilent,
        PlacedFault::LostSilent,
        PlacedFault::MisdirectedWrite,
    ];
    for fault in silent {
        let mut d = Deck::ready(deck::sizes(2, 8, (8, 1)), Scripted::default());
        let v = d.s.learn("a", "e", 8).unwrap();
        let _: Extent = d.keep("a", v, 0);
        d.io.place_disk_fault(3, fault);
        d.demote(v, 0);
        assert_eq!(
            d.s.store.disk_blocks(),
            1,
            "{fault:?}: the write said it went well"
        );
        d.s.store.policy_mut().promote = true;
        let _: Vec<Told> = told(&mut d);
        let (chunk, ok) = d.read_back(v, 0);
        assert!(!ok, "{fault:?}");
        assert!(!d.holds(chunk, v, 0, WHOLE), "{fault:?}");
        assert_eq!(told(&mut d), [Told::DiskLeave(0)], "{fault:?}");
        assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 0));
        assert!(d.s.release(chunk));
    }
}

#[test]
fn bytes_a_drive_gives_back_wrong_are_not_served() {
    let always = 1_000_000;
    let faults = [
        DiskFaults::NONE.with_bit_flip(always),
        DiskFaults::NONE.with_read_error(always),
    ];
    for fault in faults {
        let (mut d, v) = on_disk(2, 2);
        d.s.store.policy_mut().promote = true;
        d.io.set_disk_faults(fault);
        let (chunk, ok) = d.read_back(v, 0);
        assert!(!ok, "{fault:?}");
        assert_eq!(told(&mut d), [Told::DiskLeave(0)]);
        assert!(d.s.release(chunk));
        // The drive well again, the other block is read as it was kept.
        d.io.set_disk_faults(DiskFaults::NONE);
        let (other, well) = d.read_back(v, 1);
        assert!(well && d.holds(other, v, 1, WHOLE));
        assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (1, 0));
    }
}

#[test]
fn a_block_dropped_while_it_is_read_is_gone_and_its_chunk_waits_for_the_read() {
    let (mut d, v) = on_disk(4, 1);
    d.s.store.policy_mut().promote = true;
    let w = d.s.learn("b", "e", 1).unwrap();
    let other = d.keep("b", w, 0);
    let _: Vec<Told> = told(&mut d);
    let chunk = d.read(v, 0).unwrap();
    // The object is forgotten while its block is being read.
    assert!(d.s.forget("a"));
    assert_eq!(told(&mut d), [Told::DiskLeave(0)]);
    assert_eq!(d.s.store.disk_blocks(), 0);
    // A victim that goes to disk now is not written where the read reads.
    d.s.store.policy_mut().next = vec![d.s.number(other)];
    let spare = [d.s.take().unwrap(), d.s.take().unwrap()];
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Read { chunk, ok: false }]);
    let sent: Vec<Told> = told(&mut d)
        .into_iter()
        .filter(|t| matches!(t, Told::DiskAdmit(_) | Told::DiskHit(_)))
        .collect();
    assert_eq!(sent, [Told::DiskAdmit(1)], "disk chunk 0 was being read");
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 1));
    for held in [chunk, spare[0], spare[1]] {
        assert!(d.s.release(held));
    }
    // The read over, disk chunk 0 is free again: the next victim's.
    let u = d.s.learn("c", "e", 1).unwrap();
    let _: Extent = d.keep("c", u, 0);
    d.demote(u, 0);
    assert!(told(&mut d).contains(&Told::DiskAdmit(0)));
    let (back, ok) = d.read_back(u, 0);
    assert!(ok && d.holds(back, u, 0, WHOLE));
}

#[test]
fn a_reader_that_let_go_leaves_no_chunk_to_promote_into() {
    let (mut d, v) = on_disk(2, 1);
    d.s.store.policy_mut().promote = true;
    let chunk = d.read(v, 0).unwrap();
    assert!(!d.s.release(chunk), "the files hold it while they read");
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Read { chunk, ok: true }]);
    assert_eq!(told(&mut d), [Told::DiskHit(0)]);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 1));
    assert_eq!(d.s.x.free_count(), 2);
}

#[test]
fn the_default_policy_moves_a_block_to_memory_the_second_time_it_is_read() {
    let mut d: Deck<Clock> = Deck::new(2, (4, 1));
    let v = d.s.learn("a", "e", 3).unwrap();
    let _: Extent = d.keep("a", v, 0);
    assert!(d.s.has(v, 0));
    let _: Extent = d.keep("a", v, 1);
    d.settle();
    assert_eq!(
        d.s.store.disk_blocks(),
        1,
        "block 0, read once, went to disk"
    );
    // Read there once, it stays; read there again, it moves.
    let (first, ok) = d.read_back(v, 0);
    assert!(ok && d.holds(first, v, 0, WHOLE));
    assert_eq!((d.s.find(v, 0), d.s.store.disk_blocks()), (None, 1));
    assert!(d.s.release(first));
    let (second, well) = d.read_back(v, 0);
    assert!(well && d.holds(second, v, 0, WHOLE));
    assert_eq!(d.s.store.disk_blocks(), 0);
    assert_eq!(d.s.find(v, 0), Some(second));
}

#[test]
fn every_read_has_its_event_however_many_wait_to_be_taken() {
    // The tier's first event not taken, and then as many reads as it has
    // at once: an event for each is kept.
    let mut d = Deck::closed(deck::sizes(8, 8, (8, 1)), Scripted::default(), 1);
    d.take_events = false;
    d.start_open().unwrap();
    d.settle();
    let v = d.s.learn("a", "e", 8).unwrap();
    for block in 0..READS {
        let _: Extent = d.keep("a", v, block);
        d.demote(v, block);
    }
    let chunks: Vec<Extent> = (0..READS).map(|block| d.read(v, block).unwrap()).collect();
    d.settle();
    d.take_events = true;
    d.poll();
    let events = d.take();
    assert_eq!(events.len(), 1 + READS as usize);
    assert_eq!(events[0], StoreEvent::DiskReady);
    for chunk in chunks {
        assert!(events.contains(&StoreEvent::Read { chunk, ok: true }));
        assert!(d.s.release(chunk));
    }
}

#[test]
fn a_chunk_being_read_into_takes_no_block_until_the_read_has_ended() {
    let (mut d, v) = on_disk(2, 1);
    let chunk = d.read(v, 0).unwrap();
    // Whoever holds it may not keep another block in it meanwhile: the
    // read would write over it.
    assert_eq!(d.s.insert("a", v, 1, chunk), Err(StoreError::Chunk));
    assert_eq!(d.s.store.memory_blocks(), 0);
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Read { chunk, ok: true }]);
    assert!(d.holds(chunk, v, 0, WHOLE));
    // The read over, the chunk is its holder's to fill.
    d.io.buf(chunk.buf())[..WHOLE].copy_from_slice(&pattern(v, 1, WHOLE));
    assert_eq!(d.s.insert("a", v, 1, chunk), Ok(()));
    assert_eq!(d.s.find(v, 1), Some(chunk));
}
