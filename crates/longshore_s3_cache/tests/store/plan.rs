// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a store's plan adds to `Limits`, and what it refuses.

use longshore_common::io::Limits;
use longshore_s3_cache::store::{
    StoreConfig, StoreSizes, BLOCK_DEFAULT, BLOCK_MIN, BLOCK_MOST, DISK_READS_DEFAULT,
    DISK_WRITES_DEFAULT, KEY_MOST,
};
use longshore_s3_cache::ConfigError;

/// Why a plan is refused, if it is.
fn plan(limits: Limits, sizes: StoreSizes) -> Option<ConfigError> {
    StoreConfig::plan(limits, sizes).err()
}

#[test]
fn a_plan_adds_a_buffer_of_one_block_for_each_chunk() {
    let (limits, config) = StoreConfig::plan(Limits::BASE, StoreSizes::new(5, 9)).unwrap();
    assert_eq!(limits.aligned_buffers(), 5);
    assert_eq!(limits.aligned_buffer_size(), BLOCK_DEFAULT);
    assert_eq!(limits.block_size(), 4096, "direct I/O in blocks of 4 KiB");
    assert_eq!((config.memory(), config.block()), (5, 1 << 20));
    assert_eq!(
        (BLOCK_MIN, BLOCK_DEFAULT, BLOCK_MOST),
        (64 << 10, 1 << 20, 16 << 20)
    );
    assert_eq!(KEY_MOST, 1024);
    let x = config.extents(&limits);
    assert_eq!((x.count(), x.free_count()), (5, 5), "every chunk free");
}

#[test]
fn a_plan_goes_behind_the_chunks_planned_before_at_the_same_block() {
    let before = Limits::BASE
        .with_block_size(8192)
        .with_aligned_buffers(3)
        .with_aligned_buffer_size(BLOCK_MIN);
    let sizes = StoreSizes::new(2, 1).with_block(BLOCK_MIN);
    let (limits, config) = StoreConfig::plan(before, sizes).unwrap();
    assert_eq!(limits.aligned_buffers(), 5);
    assert_eq!(limits.block_size(), 8192, "the backend's own, kept");
    // The store's chunks are the two behind the three.
    let mut x = config.extents(&limits);
    assert_eq!(x.count(), 2);
    assert_eq!(x.take().unwrap().buf(), limits.aligned(3));
    assert_eq!(x.take().unwrap().buf(), limits.aligned(4));
    // At another block the class is taken.
    let other = StoreSizes::new(2, 1).with_block(BLOCK_MIN * 2);
    assert_eq!(plan(before, other), Some(ConfigError::ClassSize));
}

#[test]
fn a_block_is_a_power_of_two_within_its_bounds() {
    let block = |b| {
        let planned = StoreConfig::plan(Limits::BASE, StoreSizes::new(1, 1).with_block(b));
        planned.map(|(limits, _)| limits.aligned_buffer_size())
    };
    assert_eq!(block(BLOCK_MIN), Ok(BLOCK_MIN));
    assert_eq!(block(BLOCK_MOST), Ok(BLOCK_MOST));
    for bad in [
        0,
        4096,
        BLOCK_MIN / 2,
        BLOCK_MIN + 4096,
        3 * BLOCK_MIN,
        BLOCK_MOST * 2,
    ] {
        assert_eq!(block(bad), Err(ConfigError::Block), "{bad}");
    }
}

#[test]
fn a_block_is_a_multiple_of_the_backends_block_for_direct_io() {
    let sizes = StoreSizes::new(1, 1).with_block(BLOCK_MIN);
    assert_eq!(plan(Limits::BASE.with_block_size(BLOCK_MIN), sizes), None);
    assert_eq!(
        plan(Limits::BASE.with_block_size(BLOCK_MIN * 2), sizes),
        Some(ConfigError::Block)
    );
}

#[test]
fn a_store_has_a_chunk_a_path_and_room_for_a_key() {
    let base = Limits::BASE;
    assert_eq!(plan(base, StoreSizes::new(0, 1)), Some(ConfigError::Zero));
    assert_eq!(plan(base, StoreSizes::new(1, 0)), Some(ConfigError::Paths));
    let keys = |max| plan(base, StoreSizes::new(1, 1).with_key_max(max)).is_none();
    assert!(keys(1) && keys(KEY_MOST));
    for bad in [0, KEY_MOST + 1] {
        let sizes = StoreSizes::new(1, 1).with_key_max(bad);
        assert_eq!(plan(base, sizes), Some(ConfigError::Paths), "{bad}");
    }
}

#[test]
fn chunks_that_overflow_are_refused() {
    let sizes = |memory| StoreSizes::new(memory, 1).with_block(BLOCK_MIN);
    let taken = |chunks| {
        Limits::BASE
            .with_aligned_buffers(chunks)
            .with_aligned_buffer_size(BLOCK_MIN)
    };
    let most = u32::MAX;
    assert_eq!(
        plan(taken(most - 2), sizes(3)),
        Some(ConfigError::ClassSize)
    );
    // Every buffer of the pool is named by a u32.
    assert_eq!(
        plan(taken(most - 3).with_small_buffers(1), sizes(3)),
        Some(ConfigError::ClassSize)
    );
}

/// Limits a disk tier's files fit: small buffers that hold a path.
fn with_small() -> Limits {
    Limits::BASE.with_small_buffer_size(1024)
}

#[test]
fn a_disk_tier_adds_a_file_a_drive_and_an_operation_for_every_read_and_write() {
    let none = StoreSizes::new(4, 4).with_block(BLOCK_MIN);
    let (plain, config) = StoreConfig::plan(with_small(), none).unwrap();
    assert_eq!((plain.files_max(), plain.ops_max()), (0, 0));
    assert_eq!((config.disk(), config.tokens()), (0, 0));
    assert_eq!((DISK_READS_DEFAULT, DISK_WRITES_DEFAULT), (16, 8));
    // Three drives, five reads and two writes at once: a file slot and an
    // operation of its own a drive, and one for each read and write.
    let sizes = none
        .with_disk(9, 3)
        .with_disk_ops(5, 2)
        .with_token_base(1 << 40);
    let (limits, tiered) = StoreConfig::plan(with_small(), sizes).unwrap();
    assert_eq!((tiered.disk(), tiered.drives()), (9, 3));
    assert_eq!((limits.files_max(), limits.ops_max()), (3, 3 + 5 + 2));
    // A token an operation, and one a file for its open and close.
    assert_eq!((tiered.token_base(), tiered.tokens()), (1 << 40, 13));
    assert_eq!(limits.aligned_buffers(), 4, "the memory tier's, as before");
    // Unless set, sixteen reads and eight writes.
    let (unset, _) = StoreConfig::plan(with_small(), none.with_disk(9, 3)).unwrap();
    assert_eq!(unset.ops_max(), 3 + 16 + 8);
}

#[test]
fn a_disk_tier_has_a_drive_a_chunk_a_drive_and_room_to_read_and_write() {
    let sizes = |disk, drives| {
        StoreSizes::new(4, 4)
            .with_block(BLOCK_MIN)
            .with_disk(disk, drives)
    };
    assert_eq!(plan(with_small(), sizes(4, 0)), Some(ConfigError::Disk));
    assert_eq!(plan(with_small(), sizes(4, 5)), Some(ConfigError::Disk));
    assert_eq!(plan(with_small(), sizes(4, 4)), None, "a chunk a drive");
    assert_eq!(plan(with_small(), sizes(1, 1)), None);
    for (reads, writes) in [(0, 1), (1, 0), (0, 0)] {
        let no_room = sizes(4, 1).with_disk_ops(reads, writes);
        assert_eq!(plan(with_small(), no_room), Some(ConfigError::Disk));
    }
    assert_eq!(plan(with_small(), sizes(4, 1).with_disk_ops(1, 1)), None);
    // With no disk tier none of it is looked at.
    assert_eq!(plan(with_small(), sizes(0, 0).with_disk_ops(0, 0)), None);
}

#[test]
fn a_disk_tier_that_does_not_fit_the_backend_is_refused() {
    let sizes = StoreSizes::new(4, 4).with_block(BLOCK_MIN).with_disk(4, 2);
    // Operations and tokens are counted in what holds them.
    let many = sizes.with_disk_ops(u32::MAX, 1);
    assert_eq!(plan(with_small(), many), Some(ConfigError::Tokens));
    let high = sizes.with_token_base(u64::MAX - 3);
    assert_eq!(plan(with_small(), high), Some(ConfigError::Tokens));
    // A small buffer holds a file's path: the base limits have none.
    assert_eq!(plan(Limits::BASE, sizes), Some(ConfigError::ClassSize));
    let full = with_small().with_small_buffers(u32::MAX - 3);
    assert_eq!(plan(full, sizes), Some(ConfigError::ClassSize));
}

#[test]
fn a_log_adds_three_chunks_three_files_and_three_operations_of_its_own() {
    let sizes = StoreSizes::new(4, 4)
        .with_block(BLOCK_MIN)
        .with_disk(9, 3)
        .with_disk_ops(5, 2);
    let (plain, without) = StoreConfig::plan(with_small(), sizes).unwrap();
    assert!(!without.log());
    assert_eq!((without.memory(), without.chunks()), (4, 4));
    let (limits, logged) = StoreConfig::plan(with_small(), sizes.with_log()).unwrap();
    assert!(logged.log());
    // Three chunks of the memory tier's class are the log's own: two it
    // appends from in turn, and one a new log is written from.
    assert_eq!((logged.memory(), logged.chunks()), (4, 7));
    assert_eq!(limits.aligned_buffers(), plain.aligned_buffers() + 3);
    assert_eq!(logged.extents(&limits).count(), 7);
    // The old log and the new are open together, while one is taken
    // back and while one is rewritten, and the directory they lie in
    // after the rename, to sync it; an append to each of them is in
    // flight then, and the rename.
    assert_eq!(limits.files_max(), plain.files_max() + 3);
    assert_eq!(limits.ops_max(), plain.ops_max() + 3 + 3 + 1);
    assert_eq!(logged.tokens(), without.tokens() + 2 * 3 + 3 + 1);
    // It is rewritten past sixteen blocks, unless the plan says where.
    assert_eq!(logged.log_most(), 16 * u64::from(BLOCK_MIN));
    let (_, bound) = StoreConfig::plan(with_small(), sizes.with_log().with_log_most(4096)).unwrap();
    assert_eq!(bound.log_most(), 4096);
    // A rewrite says of 256 chunks a poll what they keep, unless the
    // plan says of how many: of one at least.
    assert_eq!(logged.log_scan(), 256);
    let scan = |chunks| {
        let sizes = sizes.with_log().with_log_scan(chunks);
        StoreConfig::plan(with_small(), sizes).unwrap().1.log_scan()
    };
    assert_eq!((scan(7), scan(1), scan(0)), (7, 1, 1));
    // A log is of a disk tier.
    let none = StoreSizes::new(4, 4).with_block(BLOCK_MIN).with_log();
    assert_eq!(plan(with_small(), none), Some(ConfigError::Disk));
}

#[test]
fn a_memory_tier_is_saved_only_where_it_fits_and_is_found_again() {
    let sizes = |memory, disk| {
        StoreSizes::new(memory, 4)
            .with_block(BLOCK_MIN)
            .with_disk(disk, 1)
    };
    let (_, plain) = StoreConfig::plan(with_small(), sizes(4, 4).with_log()).unwrap();
    assert!(!plain.save());
    let (_, saved) = StoreConfig::plan(with_small(), sizes(4, 4).with_log().with_save()).unwrap();
    assert!(saved.save());
    assert_eq!(plan(with_small(), sizes(4, 9).with_log().with_save()), None);
    // A disk tier with fewer chunks than the memory tier has no room for
    // all of it; one that keeps no log would not find it again.
    assert_eq!(
        plan(with_small(), sizes(5, 4).with_log().with_save()),
        Some(ConfigError::Save)
    );
    assert_eq!(
        plan(with_small(), sizes(4, 4).with_save()),
        Some(ConfigError::Save)
    );
    assert_eq!(
        plan(with_small(), sizes(5, 4).with_log()),
        None,
        "nothing to save"
    );
    // A stop syncs the directory each of its files lies in, one at a
    // time, in the slot a log has for its own directory: no file more.
    let files = |planned| {
        StoreConfig::plan(with_small(), planned)
            .unwrap()
            .0
            .files_max()
    };
    assert_eq!(
        files(sizes(4, 4).with_log().with_save()),
        files(sizes(4, 4).with_log())
    );
}
