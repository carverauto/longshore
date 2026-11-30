// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A log taken back, entry by entry: what a true log says is applied, and
//! every entry that says what cannot be so is refused.

use crate::store::format::Entry;
use crate::store::{Clock, DiskState, Path, Store, StoreConfig, StoreSizes, BLOCK_MIN};
use longshore_common::io::extents::Extents;
use longshore_common::io::Limits;

const B: u64 = BLOCK_MIN as u64;
/// What a whole block is written with, and a block of 100 bytes.
const WHOLE: u32 = BLOCK_MIN;
const SECTOR: u32 = 4096;

/// A store of four path slots with keys of eight bytes, and a disk tier
/// of four chunks that keeps a log; it holds nothing.
fn store() -> (Store<Clock>, Extents) {
    let sizes = StoreSizes::new(4, 4)
        .with_block(BLOCK_MIN)
        .with_key_max(8)
        .with_disk(4, 1)
        .with_log()
        .with_save();
    let before = Limits::BASE.with_small_buffer_size(1024);
    let (limits, config) = StoreConfig::plan(before, sizes).unwrap();
    (Store::new(config, &limits), config.extents(&limits))
}

/// The log is taken back: the store learns again.
fn ready(s: &mut Store<Clock>) {
    s.tier.as_mut().unwrap().state = DiskState::Ready;
}

fn path(slot: u32, key: &'static [u8], size: u64) -> Entry<'static> {
    Entry::Path {
        slot,
        size,
        origin: 0,
        etag: b"etag",
        key,
    }
}

fn add(slot: u32, block: u32, chunk: u32) -> Entry<'static> {
    Entry::Add {
        slot,
        block,
        chunk,
        len: WHOLE,
        crc: 7,
    }
}

/// The bytes of `entries`, one behind the other.
fn bytes(entries: &[Entry<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        let at = out.len();
        out.resize(at + entry.len(), 0);
        entry.put(&mut out[at..]);
    }
    out
}

/// Whether a store that holds nothing takes `entries`.
fn takes(entries: &[Entry<'_>]) -> bool {
    store().0.replay(&bytes(entries))
}

/// Two objects: `a` in slot 2 with blocks 0 and 1 in chunks 3 and 0, and
/// `b` in slot 0 with its last, short block in chunk 1.
fn true_log() -> Vec<Entry<'static>> {
    vec![
        path(2, b"a", 2 * B),
        add(2, 0, 3),
        path(0, b"b", B + 100),
        add(2, 1, 0),
        Entry::Add {
            slot: 0,
            block: 1,
            chunk: 1,
            len: SECTOR,
            crc: 9,
        },
    ]
}

#[test]
fn what_a_true_log_says_is_what_the_store_holds() {
    let (mut s, x) = store();
    assert!(s.replay(&bytes(&true_log())));
    s.replayed();
    assert_eq!((s.paths(), s.disk_blocks(), s.memory_blocks()), (2, 3, 0));
    let a = s.known(Path::new(0, b"a")).unwrap();
    let b = s.known(Path::new(0, b"b")).unwrap();
    assert_eq!(
        (a.etag(), a.size(), a.confirmed_ns()),
        (&b"etag"[..], 2 * B, 0)
    );
    assert_eq!(b.size(), B + 100);
    // Each at a version of this store's own, in the order of the log.
    assert_eq!((a.version().get(), b.version().get()), (1, 2));
    assert_eq!(s.audit(&x, &[]), Ok(()));
    // The next version named is one no path has.
    let mut x = x;
    ready(&mut s);
    let c = s.learn(&mut x, Path::new(0, b"c"), (b"e", 1), 0);
    assert_eq!(c.map(|v| v.get()), Ok(3));
}

#[test]
fn a_chunk_freed_and_a_slot_named_again_are_followed() {
    let (mut s, x) = store();
    let mut log = true_log();
    // Both blocks of `a` go, its slot is of another object, and one of
    // the chunks holds a block of that.
    log.extend([
        Entry::Free { chunk: 3 },
        Entry::Free { chunk: 0 },
        path(2, b"c", B),
        add(2, 0, 3),
    ]);
    assert!(s.replay(&bytes(&log)));
    s.replayed();
    assert_eq!((s.paths(), s.disk_blocks()), (2, 2));
    assert!(s.known(Path::new(0, b"a")).is_none());
    assert_eq!(s.known(Path::new(0, b"c")).unwrap().version().get(), 3);
    assert_eq!(s.audit(&x, &[]), Ok(()));
}

#[test]
fn a_path_whose_blocks_are_all_freed_is_forgotten() {
    let (mut s, x) = store();
    let mut log = true_log();
    log.push(Entry::Free { chunk: 1 });
    assert!(s.replay(&bytes(&log)));
    s.replayed();
    assert_eq!((s.paths(), s.disk_blocks()), (1, 2));
    assert!(s.known(Path::new(0, b"b")).is_none());
    assert_eq!(s.audit(&x, &[]), Ok(()));
    // Its slot is free for the next path learned.
    let mut x = x;
    ready(&mut s);
    assert!(s.learn(&mut x, Path::new(0, b"d"), (b"e", 1), 0).is_ok());
    assert_eq!(s.paths(), 2);
    assert_eq!(s.audit(&x, &[]), Ok(()));
}

#[test]
fn a_path_entry_that_cannot_be_so_is_refused() {
    let named = |entry: Entry<'_>| takes(&[entry]);
    assert!(named(path(3, b"a", B)), "the last slot");
    assert!(!named(path(4, b"a", B)), "no such slot");
    assert!(!named(path(0, b"", B)), "no key");
    assert!(named(path(0, b"12345678", B)), "the longest key");
    assert!(!named(path(0, b"123456789", B)), "a key too long");
    assert!(!named(path(0, b"a", (1 << 24) * B + 1)), "too many blocks");
    assert!(
        named(path(0, b"a", (1 << 24) * B)),
        "as many as there may be"
    );
    assert!(named(path(0, b"a", 0)), "an empty object");
    let etag = |etag: &'static [u8]| Entry::Path {
        slot: 0,
        size: B,
        origin: 0,
        etag,
        key: b"a",
    };
    assert!(!named(etag(b"")), "no ETag");
    assert!(named(etag(&[b'e'; 96])) && !named(etag(&[b'e'; 97])));
    // One path in two slots.
    assert!(!takes(&[path(0, b"a", B), path(1, b"a", B)]));
    // A slot named again while a block of what it was of is left.
    assert!(!takes(&[path(0, b"a", B), add(0, 0, 0), path(0, b"b", B)]));
    assert!(takes(&[path(0, b"a", B), path(0, b"b", B)]), "none left");
}

#[test]
fn an_add_that_cannot_be_so_is_refused() {
    let named = [path(1, b"a", 2 * B + 100)];
    let adds = |entry: Entry<'_>| takes(&[named[0], entry]);
    assert!(adds(add(1, 1, 3)));
    assert!(!adds(add(0, 0, 0)), "a slot of no path");
    assert!(!adds(add(4, 0, 0)), "no such slot");
    assert!(!adds(add(1, 0, 4)), "no such chunk");
    assert!(!adds(add(1, 3, 0)), "no such block");
    assert!(!adds(add(1, 2, 0)), "the short block, written whole");
    let short = |len| Entry::Add {
        slot: 1,
        block: 2,
        chunk: 0,
        len,
        crc: 1,
    };
    assert!(adds(short(SECTOR)), "the short block, up to a sector");
    assert!(!adds(short(100)) && !adds(short(0)) && !adds(short(2 * SECTOR)));
    // A chunk that keeps a block, and a block that is in a chunk.
    assert!(!takes(&[named[0], add(1, 0, 2), add(1, 1, 2)]));
    assert!(!takes(&[named[0], add(1, 0, 2), add(1, 0, 3)]));
    assert!(takes(&[named[0], add(1, 0, 2), add(1, 1, 3)]));
}

#[test]
fn a_free_that_cannot_be_so_is_refused() {
    let log = [path(1, b"a", B), add(1, 0, 2)];
    let frees = |chunk| takes(&[log[0], log[1], Entry::Free { chunk }]);
    assert!(frees(2));
    assert!(!frees(1), "a chunk that keeps nothing");
    assert!(!frees(4), "no such chunk");
    let twice = [
        log[0],
        log[1],
        Entry::Free { chunk: 2 },
        Entry::Free { chunk: 2 },
    ];
    assert!(!takes(&twice));
}

#[test]
fn bytes_that_are_no_entry_are_refused() {
    let (mut s, _) = store();
    assert!(s.replay(&[]), "a record of nothing says nothing");
    let whole = bytes(&true_log());
    for cut in 1..whole.len() {
        let (mut fresh, _) = store();
        let taken = fresh.replay(&whole[..cut]);
        // Cut between two entries it is a shorter log; inside one, none.
        let between = [23, 44, 67, 88].contains(&cut);
        assert_eq!(taken, between, "cut to {cut} bytes");
    }
    let mut unknown = whole.clone();
    unknown.push(9);
    assert!(!store().0.replay(&unknown));
}

#[test]
fn a_store_that_forgets_all_holds_nothing() {
    let (mut s, x) = store();
    assert!(s.replay(&bytes(&true_log())));
    s.replayed();
    s.forget_all();
    assert_eq!((s.paths(), s.disk_blocks()), (0, 0));
    assert_eq!(s.audit(&x, &[]), Ok(()));
    // And takes a log as one that never held anything does.
    assert!(s.replay(&bytes(&true_log())));
    s.replayed();
    assert_eq!((s.paths(), s.disk_blocks()), (2, 3));
    assert_eq!(s.known(Path::new(0, b"a")).unwrap().version().get(), 1);
}

#[test]
fn a_block_a_stop_saved_comes_back_with_its_place_in_the_order() {
    let (mut s, x) = store();
    let saved = |chunk, rank| Entry::Saved {
        slot: 2,
        block: chunk,
        chunk,
        len: WHOLE,
        crc: 7,
        rank,
    };
    let log = [path(2, b"a", 2 * B), saved(1, 2), saved(0, 1), add(2, 0, 3)];
    // Block 0 twice: the last entry names a block that is in a chunk.
    assert!(!takes(&log));
    assert!(s.replay(&bytes(&log[..3])));
    s.replayed();
    assert_eq!((s.paths(), s.disk_blocks()), (1, 2));
    let rank = |d: u32| s.tier.as_ref().unwrap().disk.get(d).unwrap().rank;
    assert_eq!((rank(0), rank(1), rank(2)), (1, 2, 0));
    assert_eq!(s.audit(&x, &[]), Ok(()));
    let tier = s.tier.as_ref().unwrap();
    assert_eq!((tier.saved, &tier.by_rank[..2]), (2, &[0, 1][..]));
    // A store that keeps no room for a save brings none back: the block
    // is one on disk like any other. So is one with a place past what
    // its memory tier holds.
    let sizes = StoreSizes::new(4, 4)
        .with_block(BLOCK_MIN)
        .with_key_max(8)
        .with_disk(4, 1)
        .with_log();
    let (limits, config) =
        StoreConfig::plan(Limits::BASE.with_small_buffer_size(1024), sizes).unwrap();
    let mut plain = Store::new(config, &limits);
    assert!(plain.replay(&bytes(&log[..3])));
    let plain_tier = plain.tier.as_ref().unwrap();
    assert_eq!(
        (plain_tier.saved, plain_tier.disk.get(0).unwrap().rank),
        (0, 0)
    );
    let (mut far, _) = store();
    assert!(far.replay(&bytes(&[log[0], saved(1, 7)])));
    assert_eq!(far.tier.as_ref().unwrap().disk.get(1).unwrap().rank, 0);
    // A saved block with no place in the order is no saved block; and
    // what an add must be, a saved block must be.
    assert!(!takes(&[log[0], saved(1, 0)]));
    assert!(!takes(&[saved(1, 1)]), "a slot of no path");
    assert!(!takes(&[log[0], saved(2, 1)]), "no such block");
}

#[test]
fn a_stop_that_begins_ends_the_places_an_earlier_stop_gave() {
    let saved = |chunk, rank| Entry::Saved {
        slot: 2,
        block: chunk,
        chunk,
        len: WHOLE,
        crc: 7,
        rank,
    };
    // What a start wrote of the stop before it, both blocks of `a`; then
    // the first went, a stop began, and saved it again.
    let log = [
        path(2, b"a", 2 * B),
        saved(0, 1),
        saved(1, 2),
        Entry::Free { chunk: 0 },
        Entry::Saving,
        saved(0, 1),
    ];
    let (mut s, x) = store();
    assert!(s.replay(&bytes(&log[..4])));
    assert_eq!(s.tier.as_ref().unwrap().saved, 2);
    assert!(s.replay(&bytes(&log[4..])));
    s.replayed();
    let tier = s.tier.as_ref().unwrap();
    let rank = |d: u32| tier.disk.get(d).unwrap().rank;
    // The block the earlier stop saved second is one on disk like any
    // other; the one the later stop saved is the only one to bring back.
    assert_eq!((rank(0), rank(1)), (1, 0));
    assert_eq!((tier.saved, tier.by_rank[0]), (1, 0));
    assert_eq!((s.paths(), s.disk_blocks()), (1, 2));
    assert_eq!(s.audit(&x, &[]), Ok(()));
    // With no block saved behind it, none is brought back.
    let (mut none, _) = store();
    assert!(none.replay(&bytes(&log[..5])));
    let after = none.tier.as_ref().unwrap();
    assert_eq!((after.saved, after.disk.get(1).unwrap().rank), (0, 0));
    assert!(takes(&[Entry::Saving]));
}

#[test]
fn the_mark_of_a_planned_stop_ends_a_log() {
    let marked = |s: &Store<Clock>| s.tier.as_ref().unwrap().log.as_ref().unwrap().marked;
    let (mut s, _) = store();
    let mut log = true_log();
    assert!(s.replay(&bytes(&log)));
    assert!(!marked(&s));
    assert!(s.replay(&bytes(&[Entry::Mark])));
    assert!(marked(&s));
    // Nothing follows it: in its record, or in another.
    assert!(!s.replay(&bytes(&[Entry::Free { chunk: 1 }])));
    assert!(!s.replay(&bytes(&[Entry::Mark])));
    assert!(s.replay(&[]), "a record of nothing says nothing");
    // A mark is a record of its own: among other entries it is none.
    log.push(Entry::Mark);
    assert!(!takes(&log));
    assert!(!takes(&[Entry::Mark, Entry::Free { chunk: 1 }]));
    assert!(takes(&[Entry::Mark]));
    // What a start wrote over a mark says nothing.
    assert!(takes(&[Entry::Retracted]));
    let mut retracted = true_log();
    retracted.push(Entry::Retracted);
    retracted.push(Entry::Free { chunk: 1 });
    let (mut again, _) = store();
    assert!(again.replay(&bytes(&retracted)));
    assert!(!marked(&again));
    // A store that forgets all forgets the mark.
    s.forget_all();
    assert!(!marked(&s));
    assert!(s.replay(&bytes(&true_log())));
}
