// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The store's check at rest, shown each kind of disagreement: books no
//! call of the store leaves behind, so they are written here by hand.

use super::{COUNTS, ENTRY, FREE, HOLD, OWNER, PATH, VERSION};
use crate::store::blocks::Place;
use crate::store::key::block_key;
use crate::store::{
    Clock, Path, Store, StoreConfig, StoreError, StoreSizes, Version, BLOCK_MIN, VERSIONS_MOST,
};
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::Limits;

/// A store of four chunks with two objects of two blocks each, the first
/// block of each in memory; the chunks those went into.
fn store() -> (Store<Clock>, Extents, [Extent; 2]) {
    let sizes = StoreSizes::new(4, 4).with_block(BLOCK_MIN).with_key_max(8);
    let (limits, config) = StoreConfig::plan(Limits::BASE, sizes).unwrap();
    let (mut s, mut x) = (Store::new(config, &limits), config.extents(&limits));
    let mut chunks = Vec::new();
    for key in [&b"a"[..], b"b"] {
        let path = Path::new(0, key);
        let size = 2 * u64::from(BLOCK_MIN);
        let version = s.learn(&mut x, path, (b"e", size), 0).unwrap();
        let chunk = s.take(&mut x).unwrap();
        s.insert(&mut x, path, (version, 0), chunk).unwrap();
        assert!(!s.release(&mut x, chunk));
        chunks.push(chunk);
    }
    (s, x, [chunks[0], chunks[1]])
}

fn broken(s: &Store<Clock>, x: &Extents) -> Option<&'static str> {
    s.audit(x, &[]).err().map(|b| b.what())
}

/// What the check says of a fresh store after `change`.
fn after(
    change: impl FnOnce(&mut Store<Clock>, &mut Extents, [Extent; 2]),
) -> Option<&'static str> {
    let (mut s, mut x, chunks) = store();
    change(&mut s, &mut x, chunks);
    broken(&s, &x)
}

#[test]
fn a_store_as_its_calls_leave_it_agrees() {
    let (s, x, _) = store();
    assert_eq!(broken(&s, &x), None);
    assert_eq!((s.memory_blocks(), s.paths()), (2, 2));
}

#[test]
fn a_chunk_that_holds_a_block_is_named_by_the_index() {
    // Its block's entry is gone.
    let gone = after(|s, _, _| assert!(s.blocks.remove(s.owners[0].key).is_some()));
    assert_eq!(gone, Some(OWNER));
}

#[test]
fn an_entry_names_the_chunk_that_holds_its_block() {
    // The entry of the first block names the second's chunk.
    let swapped = after(|s, _, chunks| {
        let key = s.owners[0].key;
        assert!(s.blocks.remove(key).is_some());
        assert!(s.blocks.insert(key, Place::Memory(chunks[1])));
    });
    assert_eq!(swapped, Some(ENTRY));
    // And an entry for a block no chunk holds is one too many.
    let extra = after(|s, _, chunks| {
        assert!(s
            .blocks
            .insert(block_key(Version(1), 1), Place::Memory(chunks[0])));
    });
    assert_eq!(extra, Some(ENTRY));
}

#[test]
fn a_chunk_that_holds_a_block_is_held_by_the_store() {
    let let_go = after(|_, x, chunks| assert_eq!(x.release(chunks[0]), Ok(true)));
    assert_eq!(let_go, Some(HOLD));
}

#[test]
fn a_block_is_of_a_path_at_its_current_version() {
    assert_eq!(
        after(|s, _, _| s.paths.get_mut(0).version = 9),
        Some(PATH),
        "its path moved on"
    );
    assert_eq!(
        after(|s, _, _| s.paths.get_mut(0).used = false),
        Some(PATH),
        "its path is gone"
    );
    assert_eq!(
        after(|s, _, _| s.paths.get_mut(0).size = 0),
        Some(PATH),
        "no such block"
    );
    // The last block of a path is one of its blocks.
    assert_eq!(after(|s, _, _| s.paths.get_mut(0).size = 1), None);
}

#[test]
fn a_path_counts_its_blocks() {
    for (blocks, in_memory) in [(2, 1), (1, 2), (0, 1), (1, 0)] {
        let miscounted = after(|s, _, _| {
            (s.paths.get_mut(1).blocks, s.paths.get_mut(1).in_memory) = (blocks, in_memory);
        });
        assert_eq!(miscounted, Some(COUNTS), "{blocks} {in_memory}");
    }
}

#[test]
fn a_version_is_one_paths_and_one_the_store_has_named() {
    // Both paths have named versions 1 and 2: the next is 3.
    assert_eq!(
        after(|s, _, _| s.next_version = 2),
        Some(VERSION),
        "a version not yet named"
    );
    assert_eq!(after(|s, _, _| s.next_version = 3), None);
    // A path with nothing cached, at the version of another, or at none.
    let third = |version: u64| {
        after(|s, x, _| {
            let learned = s.learn(x, Path::new(0, b"c"), (b"e", 1), 0);
            assert_eq!(learned, Ok(Version(3)));
            s.paths.get_mut(2).version = version;
        })
    };
    assert_eq!(third(3), None);
    assert_eq!(third(1), Some(VERSION), "a version shared");
    assert_eq!(third(0), Some(VERSION), "no version at all");
}

#[test]
fn every_chunk_is_free_holds_a_block_or_is_held_by_someone() {
    let (mut s, mut x, chunks) = store();
    let taken = s.take(&mut x).unwrap();
    assert_eq!(broken(&s, &x), Some(FREE), "a chunk nobody answers for");
    assert_eq!(s.audit(&x, &[taken]), Ok(()), "held to fetch into");
    assert_eq!(
        s.audit(&x, &[taken, taken]),
        Ok(()),
        "held twice is still one chunk"
    );
    // A chunk that holds a block is not counted again for being read.
    let read = s.find(&mut x, Version(1), 0).unwrap();
    assert_eq!(read, chunks[0]);
    assert_eq!(s.audit(&x, &[taken, read]), Ok(()));
    // A chunk named that is not held at all answers for nothing.
    assert!(s.release(&mut x, taken));
    assert!(!s.release(&mut x, read));
    assert_eq!(s.audit(&x, &[taken]), Ok(()), "a stale name is no chunk");
    let other = s.take(&mut x).unwrap();
    assert_eq!(s.audit(&x, &[taken]).err().map(|b| b.what()), Some(FREE));
    assert_eq!(s.audit(&x, &[other]), Ok(()));
}

#[test]
fn a_store_names_no_version_past_the_last() {
    let (mut s, mut x, _) = store();
    s.next_version = VERSIONS_MOST - 1;
    let last = s.learn(&mut x, Path::new(0, b"c"), (b"e", 1), 0).unwrap();
    assert_eq!(last, Version(VERSIONS_MOST - 1));
    // No version is left: nothing new is learned, of a new path or an old.
    let refused = Err(StoreError::Versions);
    assert_eq!(s.learn(&mut x, Path::new(0, b"d"), (b"e", 1), 0), refused);
    assert_eq!(s.learn(&mut x, Path::new(0, b"a"), (b"e2", 1), 0), refused);
    assert_eq!(s.paths(), 3);
    assert_eq!(
        s.known(Path::new(0, b"a")).unwrap().version(),
        Version(1),
        "kept as it was"
    );
    // What is known is still confirmed.
    assert_eq!(s.learn(&mut x, Path::new(0, b"c"), (b"e", 1), 5), Ok(last));
}
