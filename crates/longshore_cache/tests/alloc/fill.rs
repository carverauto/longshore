// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Nothing is allocated after the claims are made: requests come, wait,
//! leave and are answered, and fetches end, under the guard.

use longshore_cache::fill::{Claimed, Claims, Failure, Outcome};
use longshore_cache::store::{Path, Store, StoreConfig, StoreSizes, Version, BLOCK_MIN};
use longshore_common::io::alloc_guard::sealed;
use longshore_common::io::Limits;

/// Two versions, as a store names them.
fn versions() -> [Version; 2] {
    let sizes = StoreSizes::new(1, 2).with_block(BLOCK_MIN).with_key_max(8);
    let (limits, config) = StoreConfig::plan(Limits::BASE, sizes).unwrap();
    let (mut store, mut x) = (Store::new(config, &limits), config.extents(&limits));
    [b"a", b"b"].map(|key| {
        let path = Path::new(0, key);
        store.learn(&mut x, path, (b"etag", 1), 0).unwrap()
    })
}

#[test]
fn claims_allocate_nothing_after_they_are_made() {
    let versions = versions();
    let mut claims = Claims::new(8, 32, 5);
    let done = sealed(|| {
        let (mut fetched, mut answered, mut left) = (0u32, 0u32, 0u32);
        let mut dice = 0x2545_f491_4f6c_dd1du64;
        for round in 0..20_000u64 {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            let (version, block) = (versions[(dice & 1) as usize], (dice >> 8) as u32 % 6);
            match claims.claim(version, block, round) {
                Ok(Claimed::Fetch(..)) => fetched += 1,
                // One request in eight that waits goes away.
                Ok(Claimed::Wait(_, waiter)) if dice >> 20 & 7 == 0 => {
                    left += u32::from(claims.leave(waiter));
                }
                Ok(Claimed::Wait(..)) | Err(_) => {}
            }
            // A fetch ends, well or not, one round in three.
            if round % 3 == 0 {
                let outcome = if dice >> 30 & 3 == 0 {
                    Outcome::Failed(Failure::Transport)
                } else {
                    Outcome::Filled
                };
                if let Some(claim) = claims.claimed(version, block) {
                    let _: bool = claims.end(claim, outcome);
                }
            }
            while claims.next_answer().is_some() {
                answered += 1;
            }
            if claims.audit().is_err() {
                return Err(round);
            }
        }
        Ok((fetched, answered, left))
    });
    let (fetched, answered, left) = done.unwrap();
    assert!(
        fetched > 2_000 && answered > 4_000 && left > 500,
        "{done:?}"
    );
}
