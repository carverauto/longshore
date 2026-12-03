// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The cursor of a rewrite over the chunk table: what it finds at each
//! chunk, which chunks it has passed, and what the new log has been told
//! of them.

use crate::store::chunk::DiskChunk;
use crate::store::disk::Disk;

/// A table of four chunks that keeps a log: chunk 0 keeps a block the
/// log has been told of; chunk 1 kept one the log was told of, which is
/// gone, and the log is not told so yet; chunk 2 keeps one the log has
/// not been told of; chunk 3 is free.
fn table() -> Disk {
    let mut disk = Disk::new(4, 2, (65536, 4096));
    disk.log();
    for key in 1..=3 {
        let d = disk.take(DiskChunk::block(key, 0, (4096, 0))).unwrap();
        assert_eq!(u64::from(d) + 1, key, "chunks are taken lowest first");
        disk.keep(d);
    }
    // The log is told of chunks 0 and 1, in its first buffer.
    disk.told(0);
    disk.told(0);
    disk.give(1);
    disk
}

/// The key of the block the cursor finds: `Some(None)` for a chunk with
/// nothing to say of, `None` when the cursor is through.
fn found(disk: &Disk) -> Option<Option<u64>> {
    disk.cursor().map(|chunk| chunk.map(|c| c.key))
}

#[test]
fn the_cursor_finds_what_the_log_in_use_was_told_a_chunk_keeps() {
    let mut disk = table();
    assert_eq!((disk.passed(), disk.unbased()), (0, 0));
    assert!(!disk.is_passed(0), "nothing is passed yet");
    // Chunk 0: kept, and told.
    assert_eq!(found(&disk), Some(Some(1)));
    disk.pass(true);
    assert!(disk.is_passed(0) && !disk.is_passed(1));
    assert!(disk.is_based(0));
    // Chunk 1: told, and gone. The new log never names it, and it is
    // counted until the log in use is told it is free.
    assert_eq!(found(&disk), Some(None));
    disk.pass(false);
    assert_eq!((disk.passed(), disk.unbased()), (2, 1));
    // Chunk 2: kept, and the log in use not told yet: nothing to say.
    assert_eq!(found(&disk), Some(None));
    disk.pass(false);
    assert_eq!(disk.unbased(), 1, "neither log names it");
    // Chunk 3: free. And then the cursor is through.
    assert_eq!(found(&disk), Some(None));
    disk.pass(false);
    assert_eq!((disk.passed(), disk.unbased()), (4, 1));
    assert_eq!(found(&disk), None);
    disk.pass(true);
    assert_eq!(disk.passed(), 4, "there is no chunk to pass");
}

#[test]
fn what_a_new_log_was_told_counts_only_behind_the_cursor() {
    let mut disk = table();
    disk.pass(true);
    // Left from an earlier rewrite on a chunk not passed: it says
    // nothing, at the cursor or beyond it.
    disk.base(1);
    disk.base(3);
    assert!(!disk.is_based(1) && !disk.is_based(3));
    assert!(disk.is_based(0));
    // Freed behind the cursor: the new log named it, and names it no
    // more; the count of chunks only the old log names is as it was.
    disk.unbase(0);
    assert!(!disk.is_based(0));
    assert_eq!(disk.unbased(), 0);
    // Beyond the cursor nothing is counted.
    disk.unbase(1);
    assert_eq!(disk.unbased(), 0);
}

#[test]
fn a_chunk_only_the_old_log_names_is_counted_until_that_log_is_told() {
    let mut disk = table();
    disk.pass(true);
    disk.pass(false);
    assert_eq!(disk.unbased(), 1);
    // The old log is told chunk 1 is free: the two say the same again.
    disk.unbase(1);
    assert_eq!(disk.unbased(), 0);
    disk.unbase(1);
    assert_eq!(disk.unbased(), 0, "it is counted once");
    // A rewrite that ends leaves the cursor at the start.
    disk.unpass();
    assert_eq!((disk.passed(), disk.unbased()), (0, 0));
    assert!(!disk.is_passed(0) && !disk.is_based(0));
}
