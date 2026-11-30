// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The disk tier's books: where each chunk lies, and which are free.

use super::{Disk, DiskChunk, Use};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::BufId;

/// A block to write, of key `key`.
fn block(key: u64) -> DiskChunk {
    DiskChunk {
        state: Use::Writing,
        key,
        path: 3,
        len: 4096,
        crc: 9,
        reading: None,
    }
}

fn extent() -> Extent {
    Extents::new(BufId::new(0), 1).take().unwrap()
}

fn state(disk: &Disk, d: u32) -> Use {
    disk.get(d).unwrap().state
}

#[test]
fn chunks_go_round_the_drives_in_turn() {
    let disk = Disk::new(7, 3, 100);
    let drives: Vec<u32> = (0..7).map(|d| disk.drive(d)).collect();
    let offsets: Vec<u64> = (0..7).map(|d| disk.offset(d)).collect();
    assert_eq!(drives, [0, 1, 2, 0, 1, 2, 0]);
    assert_eq!(offsets, [0, 0, 0, 100, 100, 100, 200]);
    // The first drive has the chunk left over.
    assert_eq!(
        (disk.bytes(0), disk.bytes(1), disk.bytes(2)),
        (300, 200, 200)
    );
    let even = Disk::new(6, 3, 100);
    assert_eq!(
        (even.bytes(0), even.bytes(1), even.bytes(2)),
        (200, 200, 200)
    );
    let one = Disk::new(5, 1, 10);
    assert!((0..5).all(|d| one.drive(d) == 0 && one.offset(d) == u64::from(d) * 10));
    assert_eq!(one.bytes(0), 50);
}

#[test]
fn every_chunk_lies_inside_its_file_and_no_two_in_one_place() {
    for (chunks, drives) in [(1, 1), (5, 2), (8, 8), (9, 4), (64, 3)] {
        let disk = Disk::new(chunks, drives, 4096);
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
    let mut disk = Disk::new(3, 1, 64);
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
    let mut disk = Disk::new(1, 1, 64);
    let kept = DiskChunk {
        state: Use::Kept,
        ..block(4)
    };
    assert_eq!(disk.take(kept), Some(0));
    assert_eq!(*disk.get(0).unwrap(), block(4));
}

#[test]
fn a_chunk_given_up_is_free_and_the_next_taken() {
    let mut disk = Disk::new(3, 1, 64);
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
    let mut disk = Disk::new(2, 1, 64);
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
    let mut disk = Disk::new(2, 1, 64);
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
    let mut disk = Disk::new(1, 1, 64);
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
