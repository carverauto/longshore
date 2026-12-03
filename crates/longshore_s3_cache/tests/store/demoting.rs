// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Demotion: a memory victim the policy sends to disk is written there,
//! and is the disk tier's when its write has ended well.

use crate::deck::{self, Deck, HEAD, SECTOR, WRITES};
use crate::scripted::{Scripted, Told};
use crate::shelf::BLOCK;
use longshore_common::io::extents::Extent;
use longshore_common::sim::PlacedFault;
use longshore_s3_cache::store::{Clock, StoreError, Version};

/// A deck of `memory` chunks and a disk tier of `disk` chunks on one
/// drive, with the test's policy.
fn deck(memory: u32, disk: u32) -> Deck<Scripted> {
    Deck::ready(deck::sizes(memory, 8, (disk, 1)), Scripted::default())
}

/// What the policy was told since the last look.
fn told(d: &mut Deck<Scripted>) -> Vec<Told> {
    d.s.store.policy_mut().take()
}

/// A deck of two chunks with block 0 of a three-block object in memory
/// and on its way to disk, waiting for the next poll; the object's
/// version and the block's chunk. Block 1 is in the other chunk.
fn queued(disk: u32) -> (Deck<Scripted>, Version, Extent) {
    let mut d = deck(2, disk);
    let v = d.s.learn("a", "e", 3).unwrap();
    let first = d.keep("a", v, 0);
    // The second chunk taken leaves none free: a batch is evicted ahead.
    d.s.store.policy_mut().next = vec![d.s.number(first)];
    let _: Extent = d.keep("a", v, 1);
    assert_eq!(
        told(&mut d),
        [Told::Admit(0), Told::Victims(1), Told::Admit(1)]
    );
    (d, v, first)
}

#[test]
fn a_victim_sent_to_disk_is_written_there_and_leaves_memory() {
    let (mut d, v, first) = queued(4);
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (2, 0));
    assert!(!d.s.store.at_rest(), "a write waits to start");
    // Until it is written it is read from memory.
    assert!(d.s.has(v, 0));
    d.settle();
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (1, 1));
    assert_eq!(
        told(&mut d),
        [Told::Hit(0), Told::Leave(0), Told::DiskAdmit(0)]
    );
    assert_eq!(d.s.find(v, 0), None, "not in memory any more");
    // The chunk it left takes the next block, and the block reads back.
    let taken = d.s.take().unwrap();
    assert_eq!(taken.buf(), first.buf());
    assert!(d.s.release(taken));
    let (chunk, ok) = d.read_back(v, 0);
    assert!(ok && d.holds(chunk, v, 0, BLOCK as usize));
    assert!(d.take().is_empty(), "a write reports nothing");
}

#[test]
fn a_block_shorter_than_a_chunk_is_written_up_to_a_whole_sector() {
    // Block 1 of the object is its last 100 bytes: one sector is written
    // and checked, and no more.
    for (flipped, reads) in [(u64::from(SECTOR) - 1, false), (u64::from(SECTOR), true)] {
        let mut d = deck(2, 4);
        let v =
            d.s.learn_at(crate::shelf::path("a"), "e", u64::from(BLOCK) + 100, 0)
                .unwrap();
        let _: Extent = d.keep("a", v, 1);
        d.demote(v, 1);
        assert_eq!(d.s.store.disk_blocks(), 1);
        // Disk chunk 0 is the first behind its file's head.
        let at = u64::from(HEAD) + flipped;
        d.io.corrupt_medium_bit(&deck::path(0), at, 3).unwrap();
        let (chunk, ok) = d.read_back(v, 1);
        assert_eq!(ok, reads, "a bit flipped at byte {flipped}");
        assert!(
            d.holds(chunk, v, 1, 100),
            "the flipped bit is past the block"
        );
    }
}

#[test]
fn chunks_go_round_the_drives_each_in_its_own_place() {
    // Three blocks demoted in turn take disk chunks 0, 1 and 2: the first
    // place of each of two files, then the second place of the first. A
    // bit flipped in one place spoils the block there and no other.
    let places = [(0, 0), (1, 0), (0, u64::from(BLOCK))];
    for (spoiled, (drive, at)) in places.into_iter().enumerate() {
        let mut d = Deck::ready(deck::sizes(4, 8, (4, 2)), Scripted::default());
        let v = d.s.learn("a", "e", 3).unwrap();
        for block in 0..3 {
            let _: Extent = d.keep("a", v, block);
            d.demote(v, block);
        }
        assert_eq!(d.s.store.disk_blocks(), 3);
        let admitted: Vec<Told> = told(&mut d)
            .into_iter()
            .filter(|t| matches!(t, Told::DiskAdmit(_)))
            .collect();
        assert_eq!(
            admitted,
            [Told::DiskAdmit(0), Told::DiskAdmit(1), Told::DiskAdmit(2)]
        );
        let spoil = u64::from(HEAD) + at + 7;
        d.io.corrupt_medium_bit(&deck::path(drive), spoil, 0)
            .unwrap();
        for block in 0..3 {
            let (chunk, ok) = d.read_back(v, block);
            assert_eq!(
                ok,
                block as usize != spoiled,
                "block {block}, {spoiled} spoiled"
            );
            assert!(d.s.release(chunk));
        }
    }
}

#[test]
fn no_more_victims_wait_for_disk_than_the_tier_writes_at_once() {
    // 48 chunks: a batch of three. Three victims named for disk: two are
    // on their way, and the third is dropped, so that nothing waits.
    let mut d = deck(48, 8);
    let v = d.s.learn("a", "e", 48).unwrap();
    for block in 0..45 {
        let _: Extent = d.keep("a", v, block);
    }
    assert!(!told(&mut d).contains(&Told::Victims(3)), "three are free");
    d.s.store.policy_mut().next = vec![0, 1, 2];
    let _: Extent = d.keep("a", v, 45);
    assert_eq!(
        told(&mut d),
        [Told::Victims(3), Told::Leave(2), Told::Admit(45)],
        "the third is dropped at once"
    );
    assert_eq!(WRITES, 2);
    d.settle();
    assert_eq!(
        (d.s.store.memory_blocks(), d.s.store.disk_blocks()),
        (43, 2)
    );
    assert!(d.s.has(v, 45) && d.s.find(v, 2).is_none());
}

#[test]
fn a_victim_being_written_counts_as_one_that_waits() {
    // One victim's write is in flight: of three more named for disk, one
    // waits and two are dropped.
    let mut d = deck(48, 8);
    let v = d.s.learn("a", "e", 48).unwrap();
    for block in 0..45 {
        let _: Extent = d.keep("a", v, block);
    }
    d.s.store.policy_mut().next = vec![0];
    let first = d.s.take().unwrap();
    d.poll();
    assert!(!d.s.store.at_rest(), "written from here");
    let _: Vec<Told> = told(&mut d);
    d.s.store.policy_mut().next = vec![1, 2, 3];
    let second = d.s.take().unwrap();
    assert_eq!(
        told(&mut d),
        [Told::Victims(3), Told::Leave(2), Told::Leave(3)]
    );
    d.settle();
    assert_eq!(
        (d.s.store.memory_blocks(), d.s.store.disk_blocks()),
        (41, 2)
    );
    assert!(d.s.release(first) && d.s.release(second));
}

#[test]
fn a_write_that_fails_drops_the_block_and_frees_both_chunks() {
    let failing = [
        PlacedFault::Fail,
        PlacedFault::FailAfter,
        PlacedFault::TornReported,
        PlacedFault::LostReported,
    ];
    for fault in failing {
        let (mut d, v, first) = queued(4);
        // The file's open and its reserve were the first two operations.
        d.io.place_disk_fault(3, fault);
        d.settle();
        assert_eq!(
            (d.s.store.memory_blocks(), d.s.store.disk_blocks()),
            (1, 0),
            "{fault:?}"
        );
        assert_eq!(told(&mut d), [Told::Leave(0)], "{fault:?}");
        assert_eq!(d.read(v, 0), Err(StoreError::NotOnDisk));
        let taken = d.s.take().unwrap();
        assert_eq!(taken.buf(), first.buf(), "{fault:?}: its chunk is free");
        assert!(d.s.release(taken));
        // The disk chunk is free too: the next victim is written into it.
        d.demote(v, 1);
        assert!(told(&mut d).contains(&Told::DiskAdmit(0)), "{fault:?}");
        let (chunk, ok) = d.read_back(v, 1);
        assert!(ok && d.holds(chunk, v, 1, BLOCK as usize), "{fault:?}");
    }
}

#[test]
fn a_write_cut_short_is_finished_and_the_block_kept() {
    let (mut d, v, _) = queued(4);
    d.io.place_disk_fault(3, PlacedFault::ShortWrite);
    d.settle();
    assert_eq!(d.s.store.disk_blocks(), 1);
    let (chunk, ok) = d.read_back(v, 0);
    assert!(ok && d.holds(chunk, v, 0, BLOCK as usize));
}

#[test]
fn a_victim_evicted_before_its_write_starts_is_never_written() {
    let (mut d, _, _) = queued(4);
    assert!(d.s.forget("a"));
    assert_eq!(told(&mut d), [Told::Leave(0), Told::Leave(1)]);
    assert!(
        !d.s.store.at_rest(),
        "its place in the queue is still taken"
    );
    d.settle();
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 0));
    assert!(told(&mut d).is_empty(), "nothing went to disk");
    assert_eq!(d.s.x.free_count(), 2);
}

#[test]
fn a_victim_whose_object_changes_while_it_is_written_leaves_nothing_on_disk() {
    let (mut d, v, first) = queued(4);
    d.poll();
    assert!(!d.s.store.at_rest(), "the write is in flight");
    // The object changes: its blocks go, the one being written too.
    let changed = d.s.learn("a", "e2", 3).unwrap();
    assert_ne!(changed, v);
    assert_eq!(d.s.store.memory_blocks(), 0);
    assert_eq!(d.s.x.free_count(), 1, "the files still read the chunk");
    d.settle();
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 0));
    assert_eq!(d.s.x.free_count(), 2);
    assert_eq!(told(&mut d), [Told::Leave(0), Told::Leave(1)]);
    assert_eq!(d.read(v, 0), Err(StoreError::NotOnDisk));
    // The disk chunk it was being written into is free: the next takes it.
    let again = d.keep("a", changed, 0);
    assert_eq!(again.buf(), first.buf());
    d.demote(changed, 0);
    assert!(told(&mut d).contains(&Told::DiskAdmit(0)));
}

#[test]
fn a_victim_named_again_on_its_way_to_disk_goes_once() {
    let (mut d, v, first) = queued(4);
    // Named again for disk while it waits, and again while it is written.
    d.s.store.policy_mut().next = vec![d.s.number(first)];
    assert_eq!(d.s.take(), None);
    d.poll();
    d.s.store.policy_mut().next = vec![d.s.number(first)];
    assert_eq!(d.s.take(), None);
    assert_eq!(told(&mut d), [Told::Victims(1), Told::Victims(1)]);
    d.settle();
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (1, 1));
    assert_eq!(told(&mut d), [Told::Leave(0), Told::DiskAdmit(0)]);
    let (chunk, ok) = d.read_back(v, 0);
    assert!(ok && d.holds(chunk, v, 0, BLOCK as usize));
}

#[test]
fn a_victim_on_its_way_to_disk_that_is_then_dropped_is_dropped() {
    // Dropped while it waits, and dropped while it is written.
    for started in [false, true] {
        let (mut d, v, first) = queued(4);
        if started {
            d.poll();
        }
        d.s.store.policy_mut().next = vec![d.s.number(first)];
        d.s.store.policy_mut().drop = true;
        let taken = d.s.take();
        assert_eq!(told(&mut d), [Told::Victims(1), Told::Leave(0)]);
        // Waiting, its chunk is free at once; being written, when the
        // write has ended.
        assert_eq!(taken.is_some(), !started);
        d.settle();
        assert_eq!(
            (d.s.store.memory_blocks(), d.s.store.disk_blocks()),
            (1, 0),
            "started: {started}"
        );
        assert!(told(&mut d).is_empty());
        assert_eq!(d.read(v, 0), Err(StoreError::NotOnDisk));
        assert_eq!(d.s.x.free_count(), usize::from(started));
    }
}

#[test]
fn with_a_disk_tier_a_batch_is_evicted_before_the_last_chunk_is_taken() {
    // 48 chunks: a batch of three. The policy is asked whenever the
    // chunks free and those on their way to disk are fewer than that.
    let mut d = deck(48, 8);
    let v = d.s.learn("a", "e", 48).unwrap();
    for block in 0..44 {
        let _: Extent = d.keep("a", v, block);
    }
    let asked = |of: &mut Deck<Scripted>| told(of).contains(&Told::Victims(3));
    assert!(!asked(&mut d), "four are free");
    let one = d.s.take().unwrap();
    assert!(!asked(&mut d), "three are free");
    d.s.store.policy_mut().next = vec![0];
    let two = d.s.take().unwrap();
    assert!(asked(&mut d), "two are free");
    // Two free and one on its way are three again.
    assert!(d.s.release(two));
    let again = d.s.take().unwrap();
    assert!(!asked(&mut d), "two free, one on its way");
    let last = d.s.take().unwrap();
    assert!(asked(&mut d), "one free, one on its way");
    for chunk in [one, again, last] {
        assert!(d.s.release(chunk));
    }
}

#[test]
fn a_tier_that_is_not_ready_takes_no_victim_and_evicts_only_when_full() {
    // Its files never opened: a victim named for disk is dropped, and the
    // policy is asked only when no chunk is free.
    let mut d = Deck::closed(deck::sizes(2, 8, (4, 1)), Scripted::default(), 1);
    let v = d.s.learn("a", "e", 3).unwrap();
    let first = d.keep("a", v, 0);
    let _: Extent = d.keep("a", v, 1);
    assert_eq!(told(&mut d), [Told::Admit(0), Told::Admit(1)]);
    d.s.store.policy_mut().next = vec![d.s.number(first)];
    let taken = d.s.take().unwrap();
    assert_eq!(taken.buf(), first.buf(), "dropped, and free at once");
    assert_eq!(told(&mut d), [Told::Victims(1), Told::Leave(0)]);
    assert!(d.s.store.at_rest());
    assert_eq!(d.read(v, 0), Err(StoreError::NotOnDisk));
}

#[test]
fn a_reader_keeps_its_chunk_while_its_block_moves_to_disk() {
    let (mut d, v, first) = queued(4);
    let reading = d.s.find(v, 0).unwrap();
    assert_eq!(reading, first);
    d.settle();
    assert_eq!(d.s.store.disk_blocks(), 1);
    assert!(d.holds(reading, v, 0, BLOCK as usize));
    assert_eq!(d.s.x.free_count(), 0, "the reader holds it");
    assert!(
        d.s.release(reading),
        "and it is free when the reader is done"
    );
}

#[test]
fn a_chunk_still_being_written_takes_no_block_until_the_write_has_ended() {
    let (mut d, v, first) = queued(4);
    let reading = d.s.find(v, 0).unwrap();
    d.poll();
    // The object changes while its block is written: the chunk holds no
    // block any more, and the files still read it.
    let changed = d.s.learn("a", "e2", 3).unwrap();
    assert_eq!(
        d.s.insert("a", changed, 0, reading),
        Err(StoreError::Chunk),
        "a write that ends later would be taken for the new block's"
    );
    d.settle();
    assert_eq!((d.s.store.memory_blocks(), d.s.store.disk_blocks()), (0, 0));
    // The write over, its holder may fill it.
    assert_eq!(reading, first);
    assert_eq!(d.s.insert("a", changed, 0, reading), Ok(()));
    assert!(!d.s.release(reading));
    assert!(d.s.has(changed, 0));
}

#[test]
fn the_default_policy_sends_to_disk_only_what_was_read() {
    for read in [false, true] {
        let mut d: Deck<Clock> = Deck::new(2, (4, 1));
        let v = d.s.learn("a", "e", 3).unwrap();
        let _: Extent = d.keep("a", v, 0);
        assert!(!read || d.s.has(v, 0));
        // Taking the second chunk evicts ahead: the first block goes.
        let _: Extent = d.keep("a", v, 1);
        d.settle();
        assert_eq!(d.s.store.disk_blocks(), usize::from(read), "read: {read}");
        assert_eq!(d.s.store.memory_blocks(), 1);
    }
}
