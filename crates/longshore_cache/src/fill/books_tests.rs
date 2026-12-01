// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The fills' check of their books, shown each kind of broken books:
//! books no call of the fills leaves behind, so the table is written
//! here by hand, with no backend and no store.

use super::{CHUNK, CLAIM, FLYING, FREE, KEY, TWICE};
use crate::fill::check::COUNTS;
use crate::fill::claims::{Claim, Claimed};
use crate::fill::fills::{Fetch, Fills, NONE};
use crate::fill::judge::Asked;
use crate::fill::{FillSizes, Outcome};
use crate::store::Version;
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::BufId;

/// The version whose blocks are fetched.
const V: Version = Version(1);
/// The longest key the fills of these tests keep.
const KEY_MAX: u32 = 8;
/// What a block's fetch asked for: nothing the check reads.
const ASKED: Asked = Asked {
    first: 0,
    len: 1,
    size: 1,
    whole: true,
};

/// A path: its origin and its key.
type Of<'a> = (u16, &'a [u8]);

/// `fetch` of `path` is in flight in the first free slot, written as
/// the fills write a fetch they started.
fn occupy(fills: &mut Fills, fetch: Fetch, (origin, key): Of<'_>) {
    let at = fills.free as usize;
    let from = at * KEY_MAX as usize;
    fills.keys[from..from + key.len()].copy_from_slice(key);
    let slot = &mut fills.slots[at];
    fills.free = slot.next;
    (slot.fetch, slot.origin, slot.next) = (fetch, origin, NONE);
    slot.key_len = key.len() as u32;
    fills.flying += 1;
}

/// A fetch of block `block` of [`V`] of `path`, with a claim of its own
/// and a chunk taken from `x`, in the first free slot.
fn a_block(fills: &mut Fills, x: &mut Extents, block: u32, path: Of<'_>) {
    let Ok(Claimed::Fetch(claim, _)) = fills.claims.claim(V, block, 0) else {
        panic!("a block nobody fetches, and a free claim");
    };
    let chunk = x.take().expect("a free chunk");
    occupy(fills, fetch_of((claim, V, block, chunk)), path);
}

/// The first sight of `path`, with a claim of its own, in the first
/// free slot.
fn a_sight(fills: &mut Fills, path: Of<'_>) {
    let (claim, _) = fills.claims.open(0).expect("a free claim");
    occupy(fills, Fetch::Sight { claim }, path);
}

/// What a fetch of a block is made of.
type Parts = (Claim, Version, u32, Extent);

/// The fetch of a block made of these parts.
const fn fetch_of((claim, version, block, chunk): Parts) -> Fetch {
    Fetch::Block {
        claim,
        version,
        block,
        chunk,
        asked: ASKED,
    }
}

/// The fetch of a block in slot `at`, taken apart.
fn parts(fills: &Fills, at: usize) -> Parts {
    match fills.slots[at].fetch {
        Fetch::Block {
            claim,
            version,
            block,
            chunk,
            ..
        } => (claim, version, block, chunk),
        Fetch::Free | Fetch::Sight { .. } => panic!("slot {at} fetches no block"),
    }
}

/// Slot `at` holds the fetch of a block made of these parts.
fn set(fills: &mut Fills, at: usize, of: Parts) {
    fills.slots[at].fetch = fetch_of(of);
}

/// The claim of the first sight in slot `at`.
fn seen(fills: &Fills, at: usize) -> Claim {
    match fills.slots[at].fetch {
        Fetch::Sight { claim } => claim,
        Fetch::Free | Fetch::Block { .. } => panic!("slot {at} is no first sight"),
    }
}

/// Fills of four fetches at once beside four chunks. Slot 0 fetches
/// block 0 of the path `a`, slot 1 is the first sight of the path `b`;
/// slots 2 and 3 are free, in that order.
fn books() -> (Fills, Extents) {
    let mut fills = Fills::new(FillSizes::new(4, 8).with_key_max(KEY_MAX));
    let mut x = Extents::new(BufId::new(0), 4);
    a_block(&mut fills, &mut x, 0, (0, b"a"));
    a_sight(&mut fills, (0, b"b"));
    (fills, x)
}

/// What the check says of the books after `change`.
fn after(change: impl FnOnce(&mut Fills, &mut Extents)) -> Option<&'static str> {
    let (mut fills, mut x) = books();
    change(&mut fills, &mut x);
    fills.audit(&x).err().map(|broken| broken.what())
}

#[test]
fn books_as_the_fills_leave_them_agree() {
    assert_eq!(after(|_, _| {}), None);
    let (fills, holds) = books();
    assert_eq!((fills.in_flight(), fills.waiting(), fills.free), (2, 2, 2));
    assert_eq!(fills.held().collect::<Vec<_>>(), [parts(&fills, 0).3]);
    assert_eq!((holds.free_count(), fills.path(1).key()), (3, &b"b"[..]));
    // With no fetch, and with one in every slot.
    let none = Fills::new(FillSizes::new(1, 1));
    assert_eq!(none.audit(&Extents::new(BufId::new(0), 1)), Ok(()));
    let full = |f: &mut Fills, x: &mut Extents| {
        a_block(f, x, 1, (0, b"a"));
        a_sight(f, (0, b"c"));
        assert_eq!((f.free, f.in_flight()), (NONE, 4));
    };
    assert_eq!(after(full), None);
}

#[test]
fn broken_claims_are_told_as_the_claims_tell_them() {
    assert_eq!(after(|f, _| f.claims.waiting += 1), Some(COUNTS));
}

#[test]
fn the_fetches_in_flight_are_as_many_as_counted_and_as_claimed() {
    assert_eq!(after(|f, _| f.flying = 3), Some(FLYING));
    assert_eq!(after(|f, _| f.flying = 1), Some(FLYING));
    // A claim that is running, and no fetch has it.
    let unfetched = |f: &mut Fills, _: &mut Extents| assert!(f.claims.open(9).is_ok());
    assert_eq!(after(unfetched), Some(FLYING));
    // One that ended, with its answer still to be taken, is no fetch.
    let ended = |f: &mut Fills, _: &mut Extents| {
        let (claim, _) = f.claims.open(9).unwrap();
        assert!(f.claims.end(claim, Outcome::Filled));
        assert!(!f.at_rest());
    };
    assert_eq!(after(ended), None);
}

#[test]
fn the_free_slots_are_those_that_hold_no_fetch() {
    // A free slot the list leaves out: at its start, at its end, whole.
    assert_eq!(after(|f, _| f.free = 3), Some(FREE));
    assert_eq!(after(|f, _| f.slots[2].next = NONE), Some(FREE));
    assert_eq!(after(|f, _| f.free = NONE), Some(FREE));
    // A slot that holds a fetch in the list: behind the free ones, and
    // in place of one, so that the list is as long as it should be.
    assert_eq!(after(|f, _| f.slots[3].next = 0), Some(FREE));
    assert_eq!(after(|f, _| f.slots[2].next = 0), Some(FREE));
    assert_eq!(after(|f, _| f.free = 1), Some(FREE));
    // A list of the free slots, each once, that does not end; a ring.
    assert_eq!(after(|f, _| f.slots[3].next = 77), Some(FREE));
    assert_eq!(after(|f, _| f.slots[3].next = 4), Some(FREE));
    assert_eq!(after(|f, _| f.slots[3].next = 2), Some(FREE), "a ring");
    assert_eq!(after(|f, _| f.slots[3].next = 3), Some(FREE), "a ring");
}

#[test]
fn a_fetch_has_a_running_claim_of_its_own() {
    // The claim ended, and the fetch is still in its slot: a sight's,
    // and a block's, whose block is then claimed by none.
    let sight_ended = |f: &mut Fills, _: &mut Extents| {
        assert!(f.claims.end(seen(f, 1), Outcome::Filled));
    };
    assert_eq!(after(sight_ended), Some(CLAIM));
    let block_ended = |f: &mut Fills, _: &mut Extents| {
        assert!(f.claims.end(parts(f, 0).0, Outcome::Filled));
    };
    assert_eq!(after(block_ended), Some(CLAIM));
    // A claim of the slot's last use, of a use to come, of no slot.
    for (slot, by) in [(None, u32::MAX), (None, 1), (Some(99), 0)] {
        let other = |was: Claim| Claim {
            slot: slot.unwrap_or(was.slot),
            generation: was.generation.wrapping_add(by),
        };
        let of_sight = |f: &mut Fills, _: &mut Extents| {
            let claim = other(seen(f, 1));
            f.slots[1].fetch = Fetch::Sight { claim };
        };
        assert_eq!(after(of_sight), Some(CLAIM), "a sight, {slot:?} {by}");
        let of_block = |f: &mut Fills, _: &mut Extents| {
            let (claim, version, block, chunk) = parts(f, 0);
            set(f, 0, (other(claim), version, block, chunk));
        };
        assert_eq!(after(of_block), Some(CLAIM), "a block, {slot:?} {by}");
    }
}

#[test]
fn the_claim_of_a_block_being_fetched_is_its_fetch_s() {
    // A block nobody claimed: another number, another version.
    let unclaimed = |f: &mut Fills, _: &mut Extents| {
        let (claim, version, _, chunk) = parts(f, 0);
        set(f, 0, (claim, version, 1, chunk));
    };
    assert_eq!(after(unclaimed), Some(CLAIM));
    let elsewhere = |f: &mut Fills, _: &mut Extents| {
        let (claim, _, block, chunk) = parts(f, 0);
        set(f, 0, (claim, Version(2), block, chunk));
    };
    assert_eq!(after(elsewhere), Some(CLAIM));
    // Two fetches of two blocks, each with the other's claim.
    let crossed = |f: &mut Fills, x: &mut Extents| {
        a_block(f, x, 1, (0, b"a"));
        let (one, other) = (parts(f, 0), parts(f, 2));
        set(f, 0, (other.0, one.1, one.2, one.3));
        set(f, 2, (one.0, other.1, other.2, other.3));
    };
    assert_eq!(after(crossed), Some(CLAIM));
    // A block fetched under a claim on no block: the claims keep no key
    // of it, so the block is claimed by none.
    let unkeyed = |f: &mut Fills, x: &mut Extents| {
        let (claim, chunk) = (seen(f, 1), x.take().unwrap());
        set(f, 1, (claim, Version(2), 0, chunk));
    };
    assert_eq!(after(unkeyed), Some(CLAIM));
}

#[test]
fn a_block_is_fetched_into_a_chunk_its_fetch_holds() {
    // Let go of, and free.
    let released = |f: &mut Fills, x: &mut Extents| {
        assert_eq!(x.release(parts(f, 0).3), Ok(true));
    };
    assert_eq!(after(released), Some(CHUNK));
    // Let go of and taken again: the buffer is held, and not by what
    // the fetch names.
    let retaken = |f: &mut Fills, x: &mut Extents| {
        let was = parts(f, 0).3;
        assert_eq!(x.release(was), Ok(true));
        let now = x.take().unwrap();
        assert!(now.buf() == was.buf() && now != was);
    };
    assert_eq!(after(retaken), Some(CHUNK));
    // A buffer that is none of the store's chunks.
    let foreign = |f: &mut Fills, _: &mut Extents| {
        let (claim, version, block, _) = parts(f, 0);
        let chunk = Extents::new(BufId::new(100), 1).take().unwrap();
        set(f, 0, (claim, version, block, chunk));
    };
    assert_eq!(after(foreign), Some(CHUNK));
    // Held once more, by a reader, the chunk is still the fetch's.
    let read = |f: &mut Fills, x: &mut Extents| assert_eq!(x.hold(parts(f, 0).3), Ok(()));
    assert_eq!(after(read), None);
}

#[test]
fn a_fetch_has_a_key_no_longer_than_the_fills_keep() {
    for at in [0, 1] {
        assert_eq!(after(|f, _| f.slots[at].key_len = 0), Some(KEY), "{at}");
        let long = |f: &mut Fills, _: &mut Extents| f.slots[at].key_len = KEY_MAX + 1;
        assert_eq!(after(long), Some(KEY), "slot {at}");
        // The longest the fills keep is a key.
        let longest = |f: &mut Fills, _: &mut Extents| f.slots[at].key_len = KEY_MAX;
        assert_eq!(after(longest), None, "slot {at}");
    }
}

#[test]
fn no_two_fetches_have_the_same_claim() {
    // A claim more is running in each, so that the fetches are as many
    // as the claims: only the claim held twice is wrong.
    let sights = |f: &mut Fills, _: &mut Extents| {
        let twin = f.slots[1].fetch;
        occupy(f, twin, (0, b"c"));
        assert!(f.claims.open(9).is_ok());
    };
    assert_eq!(after(sights), Some(TWICE));
    // The same block twice, into the same chunk: not in the slot next
    // to it, a sight is between them.
    let blocks = |f: &mut Fills, x: &mut Extents| {
        assert_eq!(x.hold(parts(f, 0).3), Ok(()));
        let twin = f.slots[0].fetch;
        occupy(f, twin, (0, b"a"));
        assert!(f.claims.open(9).is_ok());
    };
    assert_eq!(after(blocks), Some(TWICE));
}

#[test]
fn no_two_sights_are_of_the_same_path() {
    // The same origin and the same key, each with its own claim.
    assert_eq!(after(|f, _| a_sight(f, (0, b"b"))), Some(TWICE));
    // Not the slot before it.
    let apart = |f: &mut Fills, _: &mut Extents| {
        a_sight(f, (0, b"c"));
        a_sight(f, (0, b"b"));
    };
    assert_eq!(after(apart), Some(TWICE));
    // Another path: of another origin, or with another key, a longer
    // one that begins the same among them.
    let others: [Of<'_>; 3] = [(1, b"b"), (0, b"c"), (0, b"bb")];
    for path in others {
        assert_eq!(after(|f, _| a_sight(f, path)), None, "{path:?}");
    }
}

#[test]
fn a_path_may_have_blocks_fetched_and_be_sighted_at_once() {
    // Two blocks of one path.
    assert_eq!(after(|f, x| a_block(f, x, 1, (0, b"a"))), None);
    // A block of a path and its first sight: the sight in the later
    // slot, and in the earlier.
    assert_eq!(after(|f, _| a_sight(f, (0, b"a"))), None);
    assert_eq!(after(|f, x| a_block(f, x, 1, (0, b"b"))), None);
}
