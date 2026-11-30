// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a store's plan adds to `Limits`, and what it refuses.

use longshore_cache::store::{
    StoreConfig, StoreSizes, BLOCK_DEFAULT, BLOCK_MIN, BLOCK_MOST, KEY_MOST,
};
use longshore_cache::ConfigError;
use longshore_common::io::Limits;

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
