// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The table of keys under the claims: keys whose probes meet are found
//! each in its own place, and one that goes leaves the others findable;
//! a claim on no block is never in it.

use super::Claims;
use crate::store::Version;

/// Versions whose block 0 starts its probe at the same slot of a table
/// for four claims, as many as asked.
fn meeting(claims: &Claims, how_many: usize) -> Vec<Version> {
    let key = |v: u64| crate::store::key::block_key(Version(v), 0);
    let home = claims.index.home(key(1));
    let all = (1..10_000).filter(|v| claims.index.home(key(*v)) == home);
    all.take(how_many).map(Version).collect()
}

#[test]
fn claims_whose_keys_meet_are_each_found_and_one_that_ends_leaves_the_rest() {
    let mut claims = Claims::new(4, 8, 7);
    let versions = meeting(&claims, 4);
    assert_eq!(versions.len(), 4, "keys that start their probes together");
    let handles: Vec<_> = versions
        .iter()
        .map(|v| {
            assert!(claims.claim(*v, 0, 1).is_ok());
            claims.claimed(*v, 0).unwrap()
        })
        .collect();
    assert_eq!(claims.audit(), Ok(()));
    // The second of the run ends: the two behind it move up, and are
    // found; the one before it stays.
    assert!(claims.end(handles[1], super::Outcome::Filled));
    assert_eq!(claims.audit(), Ok(()));
    assert_eq!(claims.claimed(versions[1], 0), None);
    for k in [0, 2, 3] {
        assert_eq!(claims.claimed(versions[k], 0), Some(handles[k]), "key {k}");
    }
    // And the first: the rest again.
    assert!(claims.end(handles[0], super::Outcome::Filled));
    assert_eq!(claims.audit(), Ok(()));
    for k in [2, 3] {
        assert_eq!(claims.claimed(versions[k], 0), Some(handles[k]), "key {k}");
    }
}

#[test]
fn a_claim_on_no_block_leaves_the_table_of_keys_as_it_was() {
    let mut claims = Claims::new(4, 8, 7);
    let versions = meeting(&claims, 3);
    for v in &versions {
        assert!(claims.claim(*v, 0, 1).is_ok());
    }
    let table = |c: &Claims| (c.index.keys.clone(), c.index.slots.clone());
    let before = table(&claims);
    // Opened, joined and ended among keys whose probes meet: no key
    // comes, goes or moves.
    let (sight, _) = claims.open(2).unwrap();
    assert_eq!(claims.audit(), Ok(()));
    assert_eq!(table(&claims), before);
    assert_eq!(claims.claims[sight.slot as usize].key, 0);
    assert!(claims.join(sight, 3).is_ok());
    assert_eq!(table(&claims), before);
    assert!(claims.end(sight, super::Outcome::Filled));
    assert_eq!(claims.audit(), Ok(()));
    assert_eq!(table(&claims), before);
    assert_eq!(claims.fetching(), 3);
    for v in &versions {
        assert!(claims.claimed(*v, 0).is_some());
    }
}

#[test]
fn a_table_is_made_for_one_claim_and_one_waiter_at_least() {
    let mut least = Claims::new(0, 0, 1);
    assert_eq!((least.claims.len(), least.waiters.len()), (1, 1));
    assert!(least.claim(Version(1), 0, 9).is_ok());
    assert_eq!(least.audit(), Ok(()));
    // Twice the slots there are claims, and eight at least.
    assert_eq!(Claims::new(3, 1, 1).index.keys.len(), 8);
    assert_eq!(Claims::new(5, 1, 1).index.keys.len(), 16);
    assert_eq!(Claims::new(8, 1, 1).index.keys.len(), 16);
    assert_eq!(Claims::new(9, 1, 1).index.keys.len(), 32);
}
