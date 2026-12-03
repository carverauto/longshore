// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What an exploration merges fills by: each part of them is in the
//! digest by what can change what they do next, and by nothing else;
//! and the bytes they will read again are named exactly. The table is
//! written here by hand, with no backend and no store.

use crate::fill::claims::{Claim, Claimed, State};
use crate::fill::fills::{Fills, Kind, Leg, Stage, NONE};
use crate::fill::judge::Asked;
use crate::fill::{FillSizes, Outcome};
use crate::store::Version;
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::BufId;
use longshore_common::sim::digest::digest_of;

/// The bytes of a block, as the cache's store is planned with them.
const BLOCK: u32 = 4096;
/// The longest key the fills of these tests keep.
const KEY_MAX: u32 = 4;
/// The version whose block is fetched.
const V: Version = Version(1);
const ASKED: Asked = Asked {
    first: 0,
    len: 1,
    size: 1,
    whole: true,
};

/// Questions whether a path is still at a version.
#[path = "digest_confirm_tests.rs"]
mod confirm;

/// Sights spoiled by a write.
#[path = "digest_spoil_tests.rs"]
mod spoil;

/// One change to fills, named.
type Change = (&'static str, fn(&mut Fills));

/// One change to what a fetch of a block is of.
type OfBlock = fn(&mut Version, &mut u32, &mut Asked);

/// Fills planned for two fetches in flight, one that waits and one
/// second request: four slots, six claims, four waiters.
fn new() -> Fills {
    let sizes = FillSizes::new(2, 4).with_room(1).with_races(1);
    Fills::new(sizes.with_key_max(KEY_MAX))
}

/// A fetch in the first free slot, in flight since 50, on `claim`; of
/// a path of `origin` and `key`, a block's into `chunk`.
fn run(
    f: &mut Fills,
    (claim, kind): (Claim, Kind),
    (origin, key): (u16, &[u8]),
    chunk: Option<Extent>,
) {
    let at = f.free as usize;
    let from = at * KEY_MAX as usize;
    f.keys[from..from + key.len()].copy_from_slice(key);
    let slot = &mut f.slots[at];
    f.free = slot.next;
    (slot.stage, slot.claim, slot.kind) = (Stage::Running, claim, kind);
    slot.legs[0] = Some(Leg { chunk, since: 50 });
    (slot.origin, slot.key_len, slot.next) = (origin, key.len() as u32, NONE);
    f.flying += 1;
}

/// [`new`] fills with block 3 of [`V`] in flight in slot 0, asked for
/// once, into the chunk of buffer 0, for the requests 10 and 11, of the
/// path `ab` of origin 0; the first sight of the path `s` of origin 1
/// in flight in slot 1, for the request 20; and slots 2 and 3 free, in
/// that order. The chunks of buffers 1 to 3 are free.
fn busy() -> (Fills, Extents) {
    let (mut f, mut x) = (new(), Extents::new(BufId::new(0), 4));
    let Ok(Claimed::Fetch(block, _)) = f.claims.claim(V, 3, 10) else {
        panic!("a block nobody fetches, and a free claim");
    };
    let Ok(Claimed::Wait(..)) = f.claims.claim(V, 3, 11) else {
        panic!("the block is being fetched");
    };
    let kind = Kind::Block {
        version: V,
        block: 3,
        asked: ASKED,
    };
    run(&mut f, (block, kind), (0, b"ab"), x.take());
    f.age(0);
    let (sight, _) = f.claims.open(20).expect("a free claim");
    run(&mut f, (sight, Kind::Sight), (1, b"s"), None);
    (f, x)
}

/// The digest of [`busy`] fills once `change` is made.
fn changed(change: fn(&mut Fills)) -> u128 {
    let (mut f, _) = busy();
    change(&mut f);
    digest_of(&f)
}

#[test]
fn the_fills_written_by_hand_are_books_the_calls_leave() {
    let (f, x) = busy();
    assert_eq!(f.audit(&x), Ok(()));
    assert_eq!((f.in_flight(), f.waiting(), f.free), (2, 3, 2));
    assert_eq!((f.slots[2].next, f.slots[3].next), (3, NONE));
}

#[test]
fn fills_alike_digest_alike_whatever_they_counted() {
    assert_eq!(digest_of(&new()), digest_of(&new()));
    let same = digest_of(&busy().0);
    assert_eq!(digest_of(&busy().0), same);
    assert_ne!(digest_of(&new()), same);
    let counted = changed(|f| {
        f.counts.blocks += 1;
        f.counts.sights += 2;
        f.counts.filled += 3;
        f.counts.races += 4;
        f.counts.ended(Outcome::Filled);
    });
    assert_eq!(counted, same);
}

#[test]
fn a_free_slot_is_in_the_digest_by_its_place_in_the_free_list_alone() {
    let same = digest_of(&busy().0);
    // Slot 2 held a fetch of block 5 of the path `zz` of origin 1, and
    // is free again, its key, claim and kind left as they were.
    let (mut f, mut x) = busy();
    let claim = f.slots[0].claim;
    let kind = Kind::Block {
        version: Version(9),
        block: 5,
        asked: ASKED,
    };
    run(&mut f, (claim, kind), (1, b"zz"), x.take());
    // Its fetch ended: it is counted in flight no more.
    (f.flying, f.slots[2].legs[0]) = (f.flying - 1, None);
    f.vacate(2);
    assert_eq!(
        (f.free, f.slots[2].next),
        (2, 3),
        "the free list is as it was"
    );
    assert_eq!(digest_of(&f), same, "vacated");
    // And with everything else it holds of that fetch, as no call
    // leaves it: its requests, its place in a list, its key's length.
    let slot = &mut f.slots[2];
    slot.legs = [
        Some(Leg {
            chunk: x.take(),
            since: 7,
        }),
        None,
    ];
    (slot.young, slot.before, slot.key_len) = (true, 1, 2);
    assert_eq!(digest_of(&f), same, "everything held before");
    // But where the free list goes from it counts.
    f.slots[2].next = NONE;
    assert_ne!(digest_of(&f), same, "the free list");
}

#[test]
fn a_key_is_in_the_digest_by_the_bytes_within_its_length() {
    let same = digest_of(&busy().0);
    // Behind the block's key `ab` and the sight's `s`: bytes of a key
    // their slots held before.
    let behind = changed(|f| {
        let k = KEY_MAX as usize;
        f.keys[2..k].copy_from_slice(b"zz");
        f.keys[k + 1..2 * k].copy_from_slice(b"qqq");
    });
    assert_eq!(behind, same);
    let within: [Change; 3] = [
        ("the block's key", |f| f.keys[1] = b'c'),
        ("the sight's key", |f| f.keys[KEY_MAX as usize] = b't'),
        ("a key's length", |f| f.slots[0].key_len = 1),
    ];
    for (what, change) in within {
        assert_ne!(changed(change), same, "{what}");
    }
}

#[test]
fn each_part_of_the_claims_is_in_the_digest() {
    let same = digest_of(&busy().0);
    let index = |f: &Fills| f.claims.index.keys.iter().position(|key| *key != 0);
    assert!(index(&busy().0).is_some(), "the block's claim is indexed");
    let parts: [Change; 9] = [
        ("a claim's state", |f| {
            f.claims.claims[0].state = State::Ended(Outcome::Filled);
        }),
        ("how many wait", |f| f.claims.claims[0].waiting = 1),
        ("who waits first", |f| f.claims.claims[0].first = 1),
        ("a waiter's tag", |f| f.claims.waiters[1].tag = 12),
        ("the free claims", |f| f.claims.free.0 = 3),
        ("the claims that ended", |f| f.claims.ended = (1, 1)),
        ("the claims' counts", |f| f.claims.fetching = 1),
        ("the index's keys", |f| {
            let at = f
                .claims
                .index
                .keys
                .iter()
                .position(|key| *key != 0)
                .unwrap();
            f.claims.index.keys[at] += 1;
        }),
        ("the index's claims", |f| {
            let at = f
                .claims
                .index
                .keys
                .iter()
                .position(|key| *key != 0)
                .unwrap();
            f.claims.index.slots[at] = 1;
        }),
    ];
    for (what, change) in parts {
        assert_ne!(changed(change), same, "{what}");
    }
    assert_ne!(changed(|f| f.claims.waiting = 2), same, "requests waiting");
    assert_ne!(
        changed(|f| f.claims.free.1 = NONE),
        same,
        "the free waiters"
    );
}

#[test]
fn each_part_of_a_slot_in_use_is_in_the_digest() {
    let same = digest_of(&busy().0);
    let parts: [Change; 12] = [
        ("the block's stage", |f| f.slots[0].stage = Stage::Late),
        ("the sight's stage", |f| f.slots[1].stage = Stage::Waiting),
        ("its claim", |f| f.slots[0].claim.generation += 1),
        ("its claim's place", |f| f.slots[0].claim.slot = 4),
        ("its young", |f| f.slots[0].young = false),
        ("its origin", |f| f.slots[0].origin = 1),
        ("the sight's origin", |f| f.slots[1].origin = 0),
        ("what is before it", |f| f.slots[0].before = 1),
        ("what is next to it", |f| f.slots[0].next = 1),
        ("the sight's next", |f| f.slots[1].next = 0),
        ("the sight's young", |f| f.slots[1].young = true),
        ("the sight's claim", |f| f.slots[1].claim.generation += 1),
    ];
    for (what, change) in parts {
        assert_ne!(changed(change), same, "{what}");
    }
}

#[test]
fn each_part_of_a_fetch_and_its_requests_is_in_the_digest() {
    let same = digest_of(&busy().0);
    let in_kind = |f: &mut Fills, change: OfBlock| {
        if let Kind::Block {
            version,
            block,
            asked,
        } = &mut f.slots[0].kind
        {
            change(version, block, asked);
        }
    };
    let kinds: [(&str, OfBlock); 6] = [
        ("its block", |_, block, _| *block = 4),
        ("its version", |version, _, _| *version = Version(2)),
        ("its first byte", |_, _, asked| asked.first = 1),
        ("its length", |_, _, asked| asked.len = 2),
        ("the object's size", |_, _, asked| asked.size = 2),
        ("whether it is whole", |_, _, asked| asked.whole = false),
    ];
    for (what, change) in kinds {
        let (mut f, _) = busy();
        in_kind(&mut f, change);
        assert_ne!(digest_of(&f), same, "{what}");
    }
    let sight_of_a_block: fn(&mut Fills) = |f| f.slots[0].kind = Kind::Sight;
    assert_ne!(
        changed(sight_of_a_block),
        same,
        "a sight in a block's place"
    );
    let legs: [Change; 6] = [
        ("a second request", |f| {
            f.slots[0].legs[1] = Some(Leg {
                chunk: None,
                since: 50,
            });
        }),
        ("no request", |f| f.slots[0].legs[0] = None),
        ("the sight's request", |f| f.slots[1].legs = [None; 2]),
        ("its chunk", |f| {
            let mut x = Extents::new(BufId::new(0), 4);
            let _: Option<Extent> = x.take();
            f.slots[0].legs[0].as_mut().unwrap().chunk = x.take();
        }),
        ("when it was sent", |f| {
            f.slots[0].legs[0].as_mut().unwrap().since = 51
        }),
        ("when the sight was sent", |f| {
            f.slots[1].legs[0].as_mut().unwrap().since = 49;
        }),
    ];
    for (what, change) in legs {
        assert_ne!(changed(change), same, "{what}");
    }
}

#[test]
fn each_list_and_count_of_the_fills_is_in_the_digest() {
    let same = digest_of(&busy().0);
    let parts: [Change; 8] = [
        ("the first free slot", |f| f.free = 3),
        ("those that wait", |f| f.room = (2, 2)),
        ("those that may be raced", |f| f.young = (NONE, NONE)),
        ("the last that may be", |f| f.young.1 = 1),
        ("fetches in flight", |f| f.flying = 1),
        ("fetches that wait", |f| f.queued = 1),
        ("second requests", |f| f.extras = 1),
        ("a time a fetch took", |f| f.times.record(5)),
    ];
    for (what, change) in parts {
        assert_ne!(changed(change), same, "{what}");
    }
}

#[test]
fn the_bytes_the_fills_will_read_again_are_the_chunks_of_their_requests() {
    let spans = |f: &Fills, block: u32| -> Vec<(BufId, u32, u32)> { f.live_spans(block).collect() };
    assert!(spans(&new(), BLOCK).is_empty(), "none in flight");
    let (mut f, mut x) = busy();
    let whole = |buf: u32| (BufId::new(buf), 0, BLOCK);
    // The block's chunk, all of it, however much has come; the sight's
    // request lands in none.
    assert_eq!(spans(&f, BLOCK), [whole(0)]);
    assert_eq!(spans(&f, 512), [(BufId::new(0), 0, 512)]);
    // Raced: the second request's chunk too.
    let second = x.take();
    f.slots[0].legs[1] = Some(Leg {
        chunk: second,
        since: 60,
    });
    assert_eq!(spans(&f, BLOCK), [whole(0), whole(1)]);
    // Answered by the second: the first, late, still lands in its own.
    f.slots[0].stage = Stage::Late;
    f.slots[0].legs[1] = None;
    assert_eq!(spans(&f, BLOCK), [whole(0)]);
    // A block in slot 2 whose second request alone is in flight.
    let claim = f.slots[0].claim;
    let kind = f.slots[0].kind;
    run(&mut f, (claim, kind), (0, b"ab"), None);
    f.slots[2].legs = [
        None,
        Some(Leg {
            chunk: x.take(),
            since: 70,
        }),
    ];
    assert_eq!(spans(&f, BLOCK), [whole(0), whole(2)]);
    // A fetch that is no more names nothing, whatever it held.
    f.vacate(2);
    f.vacate(0);
    assert!(spans(&f, BLOCK).is_empty());
    assert_eq!(f.held().count(), 0);
}

#[test]
fn a_free_waiter_is_in_the_digest_by_its_place_in_the_free_list_alone() {
    // A request that came and left: whatever it was numbered, the fills
    // are the same.
    let left = |tag: u64| {
        let mut f = busy().0;
        let waiter = match f.claims.claim(V, 3, tag) {
            Ok(Claimed::Wait(_, waiter) | Claimed::Fetch(_, waiter)) => waiter,
            Err(why) => panic!("{why:?}"),
        };
        assert!(f.claims.leave(waiter));
        digest_of(&f)
    };
    assert_eq!(left(30), left(31));
    // Nor what place it last held behind others.
    let free = |f: &Fills| f.claims.waiters.iter().position(|w| w.claim == NONE);
    let behind = |f: &mut Fills| {
        let at = free(f).expect("a free waiter");
        f.claims.waiters[at].before = 1;
    };
    let mut f = busy().0;
    behind(&mut f);
    assert_eq!(digest_of(&f), digest_of(&busy().0));
    // Its link in the free list, and its generation, are what it is.
    let mut linked = busy().0;
    let at = free(&linked).expect("a free waiter");
    linked.claims.waiters[at].next = 77;
    assert_ne!(digest_of(&linked), digest_of(&busy().0));
    let mut aged = busy().0;
    aged.claims.waiters[at].generation += 1;
    assert_ne!(digest_of(&aged), digest_of(&busy().0));
    // A waiter that waits is in it by where it waits.
    let mut moved = busy().0;
    let waits = moved.claims.waiters.iter().position(|w| w.claim != NONE);
    moved.claims.waiters[waits.expect("one waits")].before = 3;
    assert_ne!(digest_of(&moved), digest_of(&busy().0));
}
