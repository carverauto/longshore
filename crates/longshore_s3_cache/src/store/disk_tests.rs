// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The disk tier's books: where each chunk lies, and which are free.

use super::{Disk, DiskChunk, Due, Use};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::BufId;

/// A block to write, of key `key`.
fn block(key: u64) -> DiskChunk {
    DiskChunk::block(key, 3, (4096, 9))
}

fn extent() -> Extent {
    Extents::new(BufId::new(0), 1).take().unwrap()
}

fn state(disk: &Disk, d: u32) -> Use {
    disk.get(d).unwrap().state
}

#[test]
fn chunks_go_round_the_drives_in_turn() {
    let disk = Disk::new(7, 3, (100, 0));
    let drives: Vec<u32> = (0..7).map(|d| disk.drive(d)).collect();
    let offsets: Vec<u64> = (0..7).map(|d| disk.offset(d)).collect();
    assert_eq!(drives, [0, 1, 2, 0, 1, 2, 0]);
    assert_eq!(offsets, [0, 0, 0, 100, 100, 100, 200]);
    // The first drive has the chunk left over.
    assert_eq!(
        (disk.bytes(0), disk.bytes(1), disk.bytes(2)),
        (300, 200, 200)
    );
    let even = Disk::new(6, 3, (100, 0));
    assert_eq!(
        (even.bytes(0), even.bytes(1), even.bytes(2)),
        (200, 200, 200)
    );
    let one = Disk::new(5, 1, (10, 0));
    assert!((0..5).all(|d| one.drive(d) == 0 && one.offset(d) == u64::from(d) * 10));
    assert_eq!(one.bytes(0), 50);
}

#[test]
fn every_chunk_lies_inside_its_file_and_no_two_in_one_place() {
    for (chunks, drives) in [(1, 1), (5, 2), (8, 8), (9, 4), (64, 3)] {
        let disk = Disk::new(chunks, drives, (4096, 0));
        let mut places = Vec::new();
        for d in 0..chunks {
            let (drive, at) = (disk.drive(d), disk.offset(d));
            assert!(drive < drives);
            assert!(
                at + 4096 <= disk.bytes(drive),
                "{chunks} over {drives}: {d}"
            );
            assert!(
                !places.contains(&(drive, at)),
                "{chunks} over {drives}: {d}"
            );
            places.push((drive, at));
        }
        let total: u64 = (0..drives).map(|drive| disk.bytes(drive)).sum();
        assert_eq!(
            total,
            u64::from(chunks) * 4096,
            "no byte reserved for nothing"
        );
    }
}

#[test]
fn chunks_are_taken_lowest_first_each_for_the_block_it_will_hold() {
    let mut disk = Disk::new(3, 1, (64, 0));
    assert_eq!((disk.len(), disk.free_len()), (3, 3));
    assert!(disk.iter().all(|(_, c)| c.state == Use::Free));
    for d in 0..3 {
        assert_eq!(disk.take(block(u64::from(d) + 10)), Some(d));
        let taken = *disk.get(d).unwrap();
        assert_eq!(taken, block(u64::from(d) + 10));
    }
    assert_eq!((disk.free_len(), disk.take(block(1))), (0, None));
    assert_eq!(disk.get(3), None, "no such chunk");
    let numbers: Vec<u32> = disk.iter().map(|(d, _)| d).collect();
    assert_eq!(numbers, [0, 1, 2]);
}

#[test]
fn a_chunk_taken_is_being_written_whatever_the_block_given_said() {
    let mut disk = Disk::new(1, 1, (64, 0));
    let kept = DiskChunk {
        state: Use::Kept,
        ..block(4)
    };
    assert_eq!(disk.take(kept), Some(0));
    assert_eq!(*disk.get(0).unwrap(), block(4));
}

#[test]
fn a_chunk_given_up_is_free_and_the_next_taken() {
    let mut disk = Disk::new(3, 1, (64, 0));
    for key in 1..=3 {
        assert!(disk.take(block(key)).is_some());
    }
    // One whose write failed, and one that was kept and then dropped.
    disk.give(1);
    disk.keep(2);
    assert_eq!(state(&disk, 2), Use::Kept);
    disk.give(2);
    assert_eq!((state(&disk, 1), state(&disk, 2)), (Use::Free, Use::Free));
    assert_eq!((disk.get(2).unwrap().key, disk.free_len()), (0, 2));
    assert_eq!(disk.take(block(7)), Some(2), "the last given, first");
    assert_eq!(disk.take(block(8)), Some(1));
    assert_eq!(disk.take(block(9)), None);
}

#[test]
fn a_chunk_given_up_twice_is_free_once() {
    let mut disk = Disk::new(2, 1, (64, 0));
    assert_eq!(disk.take(block(1)), Some(0));
    disk.give(0);
    disk.give(0);
    assert_eq!(disk.free_len(), 2);
    assert_eq!(disk.take(block(2)), Some(0));
    assert_eq!(disk.take(block(3)), Some(1));
    assert_eq!(disk.take(block(4)), None, "two chunks, not three");
}

#[test]
fn a_chunk_being_read_is_not_free_until_the_read_has_ended() {
    let mut disk = Disk::new(2, 1, (64, 0));
    assert_eq!(disk.take(block(1)), Some(0));
    disk.keep(0);
    disk.reading(0, extent());
    assert_eq!(disk.get(0).unwrap().reading, Some(extent()));
    // Its block is dropped while the read is in flight.
    disk.give(0);
    assert_eq!((state(&disk, 0), disk.free_len()), (Use::Doomed, 1));
    disk.give(0);
    assert_eq!((state(&disk, 0), disk.free_len()), (Use::Doomed, 1));
    assert_eq!(disk.take(block(2)), Some(1), "not the one being read");
    assert_eq!(disk.take(block(3)), None);
    disk.read_done(0);
    assert_eq!((state(&disk, 0), disk.free_len()), (Use::Free, 1));
    assert_eq!(disk.get(0).unwrap().reading, None);
    assert_eq!(disk.take(block(3)), Some(0));
}

#[test]
fn a_read_that_ends_leaves_a_kept_chunk_kept() {
    let mut disk = Disk::new(1, 1, (64, 0));
    assert_eq!(disk.take(block(5)), Some(0));
    disk.keep(0);
    disk.reading(0, extent());
    disk.read_done(0);
    let chunk = *disk.get(0).unwrap();
    assert_eq!(
        (chunk.state, chunk.key, chunk.reading),
        (Use::Kept, 5, None)
    );
    assert_eq!(disk.free_len(), 0);
}

/// A tier of `chunks` chunks on one drive that keeps a log.
fn logging(chunks: u32) -> Disk {
    let mut disk = Disk::new(chunks, 1, (64, 0));
    disk.log();
    disk
}

/// A logging tier whose first `kept` chunks keep the blocks of keys 1,
/// 2, ..., each said to the log's buffer 0.
fn kept(chunks: u32, kept: u32) -> Disk {
    let mut disk = logging(chunks);
    for d in 0..kept {
        assert_eq!(disk.take(block(u64::from(d) + 1)), Some(d));
        disk.keep(d);
    }
    for d in 0..kept {
        assert_eq!(disk.due().map(|(of, _)| of), Some(d));
        disk.told(0);
    }
    assert_eq!(disk.due(), None);
    disk
}

#[test]
fn a_file_starts_with_its_head_and_its_chunks_follow() {
    let disk = Disk::new(5, 2, (100, 40));
    let offsets: Vec<u64> = (0..5).map(|d| disk.offset(d)).collect();
    assert_eq!(offsets, [40, 40, 140, 140, 240]);
    assert_eq!((disk.bytes(0), disk.bytes(1)), (340, 240));
}

#[test]
fn a_tier_with_no_log_owes_none_and_frees_at_once() {
    let mut disk = Disk::new(2, 1, (64, 0));
    assert_eq!(disk.take(block(1)), Some(0));
    disk.keep(0);
    assert_eq!(disk.due(), None);
    disk.give(0);
    assert_eq!((state(&disk, 0), disk.free_len()), (Use::Free, 2));
}

#[test]
fn a_chunk_kept_owes_the_log_its_block_in_the_order_it_was_kept() {
    let mut disk = logging(3);
    for key in [7, 8, 9] {
        assert!(disk.take(block(key)).is_some());
    }
    assert_eq!(disk.due(), None, "nothing is owed for a write in flight");
    // Kept in another order than taken.
    for d in [2, 0, 1] {
        disk.keep(d);
    }
    for (d, key) in [(2, 9), (0, 7), (1, 8)] {
        let Some((of, Due::Add(owed))) = disk.due() else {
            panic!("chunk {d} owes an add");
        };
        assert_eq!((of, owed.key, owed.state), (d, key, Use::Kept));
        assert!(!disk.get(d).unwrap().logged && disk.get(d).unwrap().queued);
        disk.told(0);
        assert!(disk.get(d).unwrap().logged && !disk.get(d).unwrap().queued);
    }
    assert_eq!(disk.due(), None);
    disk.told(0);
    assert_eq!(
        disk.free_len(),
        0,
        "telling with nothing owed changes nothing"
    );
}

#[test]
fn a_chunk_the_log_names_is_free_only_when_its_freeing_is_appended() {
    let mut disk = kept(3, 3);
    disk.give(1);
    assert_eq!((state(&disk, 1), disk.free_len()), (Use::Dropped, 0));
    assert_eq!(disk.due(), Some((1, Due::Free)));
    disk.give(1);
    assert_eq!(disk.due(), Some((1, Due::Free)), "given up once");
    // Its freeing goes into buffer 1; another chunk's into buffer 0.
    disk.told(1);
    assert!(disk.get(1).unwrap().freeing && !disk.get(1).unwrap().queued);
    assert_eq!((disk.due(), disk.free_len()), (None, 0));
    disk.give(2);
    disk.give(0);
    disk.told(0);
    disk.told(0);
    assert_eq!(disk.take(block(5)), None, "none is free yet");
    disk.appended(1);
    assert_eq!((state(&disk, 1), disk.free_len()), (Use::Free, 1));
    assert_eq!(state(&disk, 2), Use::Dropped, "its buffer is not appended");
    disk.appended(1);
    assert_eq!(disk.free_len(), 1, "a buffer frees its chunks once");
    disk.appended(0);
    assert_eq!(disk.free_len(), 3);
    assert!(disk.iter().all(|(_, c)| c.state == Use::Free && !c.freeing));
    assert_eq!(disk.take(block(5)), Some(2), "the last freed, first");
}

#[test]
fn a_block_dropped_before_the_log_heard_of_it_owes_nothing() {
    let mut disk = logging(2);
    assert_eq!(disk.take(block(1)), Some(0));
    disk.keep(0);
    disk.give(0);
    // It keeps its place in the queue, and leaves it free.
    assert_eq!((state(&disk, 0), disk.free_len()), (Use::Dropped, 1));
    assert_eq!(disk.due(), Some((0, Due::Nothing)));
    disk.told(0);
    assert_eq!((state(&disk, 0), disk.free_len()), (Use::Free, 2));
    assert_eq!(disk.due(), None);
    // A chunk whose write failed was never kept: free at once.
    assert_eq!(disk.take(block(2)), Some(0));
    disk.give(0);
    assert_eq!((state(&disk, 0), disk.due()), (Use::Free, None));
}

#[test]
fn a_chunk_being_read_waits_for_the_read_and_then_for_the_log() {
    // The log names it: its freeing is owed when the read has ended.
    let mut disk = kept(2, 1);
    disk.reading(0, extent());
    disk.give(0);
    assert_eq!((state(&disk, 0), disk.due()), (Use::Doomed, None));
    disk.read_done(0);
    assert_eq!(state(&disk, 0), Use::Dropped);
    assert_eq!(disk.due(), Some((0, Due::Free)));
    disk.told(0);
    disk.appended(0);
    assert_eq!((state(&disk, 0), disk.free_len()), (Use::Free, 2));

    // The log has not heard of it: it leaves the queue while it is read,
    // and is free when the read has ended.
    let mut unsaid = logging(2);
    assert_eq!(unsaid.take(block(1)), Some(0));
    unsaid.keep(0);
    unsaid.reading(0, extent());
    unsaid.give(0);
    assert_eq!(unsaid.due(), Some((0, Due::Nothing)));
    unsaid.told(0);
    assert_eq!((state(&unsaid, 0), unsaid.free_len()), (Use::Doomed, 1));
    unsaid.read_done(0);
    assert_eq!((state(&unsaid, 0), unsaid.free_len()), (Use::Free, 2));

    // Or the read ends first: it is still in the queue, and owes nothing.
    let mut queued = logging(2);
    assert_eq!(queued.take(block(1)), Some(0));
    queued.keep(0);
    queued.reading(0, extent());
    queued.give(0);
    queued.read_done(0);
    assert_eq!((state(&queued, 0), queued.free_len()), (Use::Dropped, 1));
    assert_eq!(queued.due(), Some((0, Due::Nothing)));
    queued.told(0);
    assert_eq!(queued.free_len(), 2);
}

#[test]
fn a_log_taken_back_restores_chunks_and_frees_them_again() {
    let mut disk = logging(4);
    assert!(disk.restore(2, block(7)));
    assert!(disk.restore(0, block(8)));
    assert!(!disk.restore(2, block(9)), "a chunk that keeps a block");
    assert!(!disk.restore(4, block(9)), "no such chunk");
    assert_eq!((state(&disk, 2), disk.get(2).unwrap().key), (Use::Kept, 7));
    assert!(!disk.forget(1) && !disk.forget(4), "chunks that keep none");
    assert!(disk.forget(2));
    assert_eq!(state(&disk, 2), Use::Free);
    assert!(disk.restore(3, block(9)));
    disk.restored();
    // The free are those that keep nothing, lowest first, and what is
    // kept is owed to the new log, lowest first.
    assert_eq!(disk.free_len(), 2);
    for d in [0, 3] {
        assert_eq!(disk.due().map(|(of, _)| of), Some(d));
        assert!(matches!(disk.due(), Some((_, Due::Add(_)))));
        disk.told(0);
    }
    assert_eq!(disk.due(), None);
    assert_eq!(disk.take(block(1)), Some(1));
    assert_eq!(disk.take(block(1)), Some(2));
    assert_eq!(disk.take(block(1)), None);
}

#[test]
fn a_tier_cleared_holds_nothing_and_owes_nothing() {
    let mut disk = kept(3, 2);
    disk.give(0);
    disk.told(1);
    assert_eq!(disk.take(block(9)), Some(2));
    disk.keep(2);
    disk.clear();
    assert_eq!((disk.free_len(), disk.due()), (3, None));
    assert!(disk.iter().all(|(_, c)| c.state == Use::Free));
    disk.appended(1);
    assert_eq!(disk.free_len(), 3, "nothing waits for a buffer");
    for d in 0..3 {
        assert_eq!(disk.take(block(1)), Some(d));
    }
}
