// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a log says of planned stops, taken back: the blocks a stop
//! saved and their order, a stop that begins, the mark, and what a start
//! wrote over it.

use super::tests::{add, bytes, path, store, takes, true_log, B, WHOLE};
use crate::store::format::Entry;
use crate::store::{Clock, Store, StoreConfig, StoreSizes, BLOCK_MIN};
use longshore_common::io::Limits;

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
    // What a start of this boot wrote over a mark ends the log as the
    // mark did, and is no mark; it too is a record of its own.
    let ended = |of: &Store<Clock>| of.tier.as_ref().unwrap().log.as_ref().unwrap().retracted;
    let here = Entry::Retracted { boot: [0; 16] };
    let (mut again, _) = store();
    assert!(again.replay(&bytes(&true_log())));
    assert!(again.replay(&bytes(&[here])));
    assert!(ended(&again) && !marked(&again));
    assert!(!again.replay(&bytes(&[Entry::Free { chunk: 1 }])));
    assert!(!takes(&[here, Entry::Free { chunk: 1 }]));
    assert!(
        !takes(&[path(2, b"a", 2 * B), here]),
        "behind another entry of its record"
    );
    // What a start of another boot wrote there says nothing of now.
    let (mut other, _) = store();
    assert!(other.replay(&bytes(&[Entry::Retracted { boot: [9; 16] }])));
    assert!(!ended(&other) && !marked(&other));
    again.forget_all();
    assert!(!ended(&again));
    // A store that forgets all forgets the mark.
    s.forget_all();
    assert!(!marked(&s));
    assert!(s.replay(&bytes(&true_log())));
}
