// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a store knows of objects: versions that are never given twice, a
//! new one for a new ETag, and a table that gives up a path to learn one.

use crate::shelf::{Shelf, BLOCK, KEY_MAX};
use longshore_s3_cache::store::{Path, StoreError, BLOCKS_MOST, ETAG_MOST, VERSIONS_MOST};

fn path(key: &str) -> Path<'_> {
    Path::new(0, key.as_bytes())
}

#[test]
fn a_path_learned_is_known_as_the_origin_said() {
    let mut s = Shelf::new(2, 4);
    assert!(s.store.known(path("a")).is_none());
    let v = s.learn_at(path("a"), "\"e1\"", 1234, 77).unwrap();
    assert_eq!(v.get(), 1, "versions count from 1");
    let known = s.store.known(path("a")).unwrap();
    assert_eq!(known.version(), v);
    assert_eq!((known.etag(), known.size()), (&b"\"e1\""[..], 1234));
    assert_eq!(known.confirmed_ns(), 77);
    assert_eq!(s.store.paths(), 1);
    assert!(s.store.known(path("b")).is_none());
    assert_eq!(VERSIONS_MOST, 1 << 40);
}

#[test]
fn the_same_etag_and_size_confirm_and_keep_the_version() {
    let mut s = Shelf::new(2, 4);
    let v = s.learn_at(path("a"), "e", 500, 10).unwrap();
    assert_eq!(s.fill("a", v, 0).map(|_| ()), Ok(()));
    assert_eq!(s.learn_at(path("a"), "e", 500, 99), Ok(v));
    assert_eq!(s.store.known(path("a")).unwrap().confirmed_ns(), 99);
    assert!(s.has(v, 0), "its blocks stay");
    assert_eq!(s.store.paths(), 1);
}

#[test]
fn another_etag_or_size_is_another_version_and_the_old_blocks_go() {
    for (etag, size) in [
        ("e2", 3 * u64::from(BLOCK)),
        ("e1", 3 * u64::from(BLOCK) - 1),
    ] {
        let mut s = Shelf::new(4, 4);
        let old = s.learn("a", "e1", 3).unwrap();
        for block in 0..3 {
            s.keep("a", old, block);
        }
        let new = s.learn_at(path("a"), etag, size, 5).unwrap();
        assert!(new > old, "a version no object had");
        assert_eq!(s.store.known(path("a")).unwrap().version(), new);
        assert_eq!(
            s.store.memory_blocks(),
            0,
            "nothing of the old version is kept"
        );
        assert!(!s.has(old, 0) && !s.has(new, 0));
        assert_eq!(s.x.free_count(), 4, "and its chunks are free");
        // A fill that was under way for the old version is refused.
        let chunk = s.take().unwrap();
        assert_eq!(s.insert("a", old, 0, chunk), Err(StoreError::Stale));
        assert!(s.release(chunk));
    }
}

#[test]
fn a_version_is_never_given_twice() {
    let mut s = Shelf::new(2, 2);
    let mut seen = Vec::new();
    for round in 0..4 {
        for key in ["a", "b", "c"] {
            let v = s.learn(key, &format!("e{round}"), 1).unwrap();
            assert!(!seen.contains(&v), "{key} round {round}");
            seen.push(v);
        }
        assert!(s.forget("c") || s.forget("b"));
    }
    assert_eq!(seen.len(), 12);
    assert!(seen.windows(2).all(|w| w[0] < w[1]), "ever higher");
    let numbers: Vec<u64> = seen.iter().map(|v| v.get()).collect();
    assert_eq!(
        numbers,
        (1..=12).collect::<Vec<u64>>(),
        "from 1, one by one"
    );
}

#[test]
fn a_path_forgotten_takes_its_blocks_with_it() {
    let mut s = Shelf::new(4, 4);
    let a = s.learn("a", "e", 2).unwrap();
    let b = s.learn("b", "e", 1).unwrap();
    s.keep("a", a, 0);
    s.keep("a", a, 1);
    s.keep("b", b, 0);
    assert!(s.forget("a"));
    assert!(s.store.known(path("a")).is_none());
    assert!(!s.has(a, 0) && !s.has(a, 1));
    assert!(s.has(b, 0), "another path's stay");
    assert_eq!((s.store.memory_blocks(), s.store.paths()), (1, 1));
    assert!(!s.forget("a"), "not known any more");
    assert!(!s.forget("never"));
}

#[test]
fn the_same_key_at_two_origins_is_two_objects() {
    let mut s = Shelf::new(2, 4);
    let here = s.learn_at(Path::new(1, b"k"), "e", 100, 0).unwrap();
    let there = s.learn_at(Path::new(2, b"k"), "e", 100, 0).unwrap();
    assert_ne!(here, there);
    assert_eq!(s.store.paths(), 2);
    assert!(s.store.forget(&mut s.x, Path::new(1, b"k")));
    assert_eq!(s.store.known(Path::new(2, b"k")).unwrap().version(), there);
}

#[test]
fn what_cannot_be_cached_is_refused_and_nothing_learned() {
    let mut s = Shelf::new(1, 4);
    let long = "k".repeat(KEY_MAX as usize + 1);
    let big = BLOCKS_MOST * u64::from(BLOCK);
    for (key, etag, size, why) in [
        ("", "e".to_string(), 1, StoreError::Key),
        (long.as_str(), "e".to_string(), 1, StoreError::Key),
        ("a", String::new(), 1, StoreError::NoEtag),
        ("a", "e".repeat(ETAG_MOST + 1), 1, StoreError::Etag),
        ("a", "e".to_string(), big + 1, StoreError::TooLarge),
    ] {
        assert_eq!(s.learn_at(path(key), &etag, size, 0), Err(why), "{why:?}");
        assert_eq!(s.store.paths(), 0);
    }
    // Each bound itself is taken.
    assert!(s
        .learn_at(path(&long[1..]), &"e".repeat(ETAG_MOST), big, 0)
        .is_ok());
    assert_eq!(
        s.store.known(path(&long[1..])).unwrap().etag().len(),
        ETAG_MOST
    );
    assert_eq!((BLOCKS_MOST, ETAG_MOST), (1 << 24, 96));
}

#[test]
fn a_full_table_gives_up_a_path_with_no_block_in_memory() {
    let mut s = Shelf::new(2, 2);
    let a = s.learn("a", "e", 1).unwrap();
    s.know("b", "e", 1);
    s.keep("a", a, 0);
    // `b` has nothing in memory: it makes room for `c`.
    let c = s.learn("c", "e", 1).unwrap();
    assert!(s.store.known(path("b")).is_none());
    assert!(s.store.known(path("a")).is_some() && s.store.known(path("c")).is_some());
    assert_eq!(s.store.paths(), 2);
    // Now both have a block in memory: there is none to give up.
    s.keep("c", c, 0);
    assert_eq!(s.learn("d", "e", 1), Err(StoreError::Full));
    assert_eq!(s.store.paths(), 2);
    assert!(s.has(a, 0) && s.has(c, 0), "nothing was dropped for it");
    // A path already known is still learned anew.
    assert!(s.learn("a", "e2", 1).is_ok());
}

#[test]
fn paths_are_given_up_in_turn() {
    let mut s = Shelf::new(1, 3);
    for key in ["a", "b", "c"] {
        s.know(key, "e", 1);
    }
    let known = |of: &Shelf, key: &str| of.store.known(path(key)).is_some();
    s.know("d", "e", 1);
    assert!(
        !known(&s, "a") && known(&s, "b") && known(&s, "c"),
        "the first, first"
    );
    s.know("e", "e", 1);
    assert!(
        !known(&s, "b") && known(&s, "c") && known(&s, "d"),
        "then the next"
    );
    s.know("f", "e", 1);
    assert!(!known(&s, "c") && known(&s, "d") && known(&s, "e") && known(&s, "f"));
}

#[test]
fn many_paths_come_and_go_and_each_is_found_by_its_own_key() {
    // More keys than slots in the table's index would hold without
    // probing, learned and forgotten in an order that leaves gaps.
    let mut s = Shelf::new(1, 40);
    let key = |i: u32| format!("key-{i}");
    let mut versions = std::collections::HashMap::new();
    for i in 0..40 {
        let _: Option<_> = versions.insert(i, s.learn(&key(i), "e", 1).unwrap());
    }
    for i in (0..40).filter(|i| i % 3 == 0) {
        assert!(s.forget(&key(i)));
        let _: Option<_> = versions.remove(&i);
    }
    for i in 100..113 {
        let _: Option<_> = versions.insert(i, s.learn(&key(i), "e", 1).unwrap());
    }
    for i in 0..120 {
        let known = s.store.known(path(&key(i))).map(|k| k.version());
        assert_eq!(known, versions.get(&i).copied(), "key {i}");
    }
    assert_eq!(s.store.paths(), versions.len());
}
