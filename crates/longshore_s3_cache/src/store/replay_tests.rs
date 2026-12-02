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

pub(super) const B: u64 = BLOCK_MIN as u64;
/// What a whole block is written with, and a block of 100 bytes.
pub(super) const WHOLE: u32 = BLOCK_MIN;
const SECTOR: u32 = 4096;

/// A store of four path slots with keys of eight bytes, and a disk tier
/// of four chunks that keeps a log; it holds nothing.
pub(super) fn store() -> (Store<Clock>, Extents) {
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

pub(super) fn path(slot: u32, key: &'static [u8], size: u64) -> Entry<'static> {
    Entry::Path {
        slot,
        size,
        origin: 0,
        etag: b"etag",
        key,
        heads: None,
    }
}

pub(super) fn add(slot: u32, block: u32, chunk: u32) -> Entry<'static> {
    Entry::Add {
        slot,
        block,
        chunk,
        len: WHOLE,
        crc: 7,
    }
}

/// The bytes of `entries`, one behind the other.
pub(super) fn bytes(entries: &[Entry<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        let at = out.len();
        out.resize(at + entry.len(), 0);
        entry.put(&mut out[at..]);
    }
    out
}

/// Whether a store that holds nothing takes `entries`.
pub(super) fn takes(entries: &[Entry<'_>]) -> bool {
    store().0.replay(&bytes(entries))
}

/// Two objects: `a` in slot 2 with blocks 0 and 1 in chunks 3 and 0, and
/// `b` in slot 0 with its last, short block in chunk 1.
pub(super) fn true_log() -> Vec<Entry<'static>> {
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
        heads: None,
    };
    assert!(!named(etag(b"")), "no ETag");
    assert!(named(etag(&[b'e'; 96])) && !named(etag(&[b'e'; 97])));
    // Every object taken back is given a version, and there is a last
    // one.
    let (mut last, _) = store();
    last.next_version = crate::store::VERSIONS_MOST - 1;
    assert!(last.replay(&bytes(&[path(0, b"a", B)])));
    assert_eq!(last.next_version, crate::store::VERSIONS_MOST);
    assert!(!last.replay(&bytes(&[path(1, b"b", B)])), "none is left");
    // One path in two slots, while a block of it is left in the first.
    assert!(!takes(&[path(0, b"a", B), add(0, 0, 0), path(1, b"a", B)]));
    assert!(takes(&[path(0, b"a", B), path(1, b"a", B)]), "none left");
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
        let between = [25, 46, 71, 92].contains(&cut);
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
fn an_object_that_went_and_came_again_in_another_slot_is_taken_back() {
    // `a` in slot 2 with a block; the block freed and `a` forgotten;
    // `a` learned again, into slot 0, with a block.
    let log = [
        path(2, b"a", 2 * B),
        add(2, 0, 3),
        Entry::Free { chunk: 3 },
        path(0, b"a", B),
        add(0, 0, 1),
    ];
    let (mut s, mut x) = store();
    assert!(s.replay(&bytes(&log)));
    s.replayed();
    assert_eq!((s.paths(), s.disk_blocks()), (1, 1));
    assert_eq!(s.audit(&x, &[]), Ok(()));
    ready(&mut s);
    let known = s.known(Path::new(0, b"a")).unwrap();
    assert_eq!(known.size(), B);
    let version = known.version();
    assert!(
        s.find(&mut x, version, 0).is_none(),
        "on disk, not in memory"
    );
}

#[test]
fn the_lines_describing_an_object_come_back_with_it() {
    let lines = b"Content-Type: text/plain\r\nx-amz-meta-owner: me\r\n";
    let described = Entry::Path {
        slot: 0,
        size: B,
        origin: 0,
        etag: b"etag",
        key: b"a",
        heads: Some(lines),
    };
    let (mut s, _) = store();
    let log = [described, add(0, 0, 0), path(1, b"b", B), add(1, 0, 1)];
    assert!(s.replay(&bytes(&log)));
    s.replayed();
    let a = s.known(Path::new(0, b"a")).unwrap();
    assert_eq!(a.headers(), Some(&lines[..]), "described as it was");
    let b = s.known(Path::new(0, b"b")).unwrap();
    assert_eq!(
        b.headers(),
        None,
        "not described: asked of the origin first"
    );
    // Lines that do not fit this store's room leave it undescribed.
    let wide = [b'v'; 5000];
    let mut long = b"x-amz-meta-a: ".to_vec();
    long.extend_from_slice(&wide);
    long.extend_from_slice(b"\r\n");
    let (mut small, _) = store();
    let too_long = Entry::Path {
        slot: 0,
        size: B,
        origin: 0,
        etag: b"etag",
        key: b"a",
        heads: Some(&long),
    };
    assert!(small.replay(&bytes(&[too_long, add(0, 0, 0)])));
    small.replayed();
    assert_eq!(small.known(Path::new(0, b"a")).unwrap().headers(), None);
}
