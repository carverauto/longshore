// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The filling half of the cache. Claims do no I/O, so their tests need
//! no backend; their books are checked after every call
//! (`Claims::audit`).

#[cfg(test)]
mod claiming;
#[cfg(test)]
mod props;

use longshore_cache::store::{Path, Store, StoreConfig, StoreSizes, Version, BLOCK_MIN};
use longshore_common::io::Limits;

/// The first `n` versions a store names: a version is a number only a
/// store gives.
#[cfg(test)]
fn versions(n: u32) -> Vec<Version> {
    let sizes = StoreSizes::new(1, n).with_block(BLOCK_MIN).with_key_max(8);
    let (limits, config) = StoreConfig::plan(Limits::BASE, sizes).unwrap();
    let (mut store, mut x) = (Store::new(config, &limits), config.extents(&limits));
    (0..n)
        .map(|k| {
            let key = k.to_le_bytes();
            let path = Path::new(0, &key);
            store.learn(&mut x, path, (b"etag", 1), 0).unwrap()
        })
        .collect()
}
