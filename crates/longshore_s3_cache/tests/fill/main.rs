// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The filling half of the cache. Claims do no I/O, so their tests need
//! no backend; their books are checked after every call
//! (`Claims::audit`).

#[cfg(test)]
mod asking_anew;
#[cfg(test)]
mod campaign;
#[cfg(test)]
mod changing;
#[cfg(test)]
mod claiming;
#[cfg(test)]
mod confirm_failing;
#[cfg(test)]
mod confirming;
#[cfg(test)]
mod drive;
#[cfg(test)]
mod filling;
#[cfg(test)]
mod full;
#[cfg(test)]
mod joining;
#[cfg(test)]
#[path = "../common/origin.rs"]
mod origin;
#[cfg(test)]
mod origin_checks;
#[cfg(test)]
mod origins;
#[cfg(test)]
mod paths;
#[cfg(test)]
mod paths_faulty;
#[cfg(test)]
mod paths_objects;
#[cfg(test)]
mod props;
#[cfg(test)]
mod racing;
#[cfg(test)]
mod refusing;
#[cfg(test)]
mod sight_failing;
#[cfg(test)]
mod sighting;
#[cfg(test)]
mod spoiling;
#[cfg(test)]
mod tokens;
#[cfg(test)]
mod waiting;
#[cfg(test)]
mod wrong;

use longshore_common::io::Limits;
use longshore_s3_cache::store::{Path, Store, StoreConfig, StoreSizes, Version, BLOCK_MIN};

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
