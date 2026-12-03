// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The fills' check of their books, shown each kind of broken books:
//! books no call of the fills leaves behind, so the table is written
//! here by hand, with no backend and no store.

use super::{CHUNK, CLAIM, KEY, LEGS, TWICE};
use crate::fill::check;
use crate::fill::claims::{Claim, Claimed};
use crate::fill::fills::Stage::{Free, Late, Running, Waiting};
use crate::fill::fills::{Fills, Kind, Leg, Stage, NONE};
use crate::fill::judge::Asked;
use crate::fill::{FillSizes, Outcome};
use crate::store::Version;
use longshore_common::io::extents::{Extent, Extents};
use longshore_common::io::BufId;

/// The counts and the lists, shown the same way.
#[path = "books_lists_tests.rs"]
mod lists;

/// Questions whether a path is still at a version.
#[path = "books_confirm_tests.rs"]
mod confirm;

/// Sights spoiled by a write.
#[path = "books_spoil_tests.rs"]
mod spoil;

/// The version whose blocks are fetched.
const V: Version = Version(1);
/// The longest key the fills of these tests keep.
const KEY_MAX: u32 = 8;
/// A path, its origin and its key; and the one most blocks here are of.
type Of<'a> = (u16, &'a [u8]);
const A: Of<'static> = (0, b"a");
/// When each of a fetch's two requests was sent, if it is in flight;
/// and those of a fetch asked for once, at 50.
type Sent = [Option<u64>; 2];
const ONCE: Sent = [Some(50), None];

/// A fetch in the first free slot, as the calls leave one at `stage`:
/// of block `block` of [`V`], or with none the first sight of `path`,
/// on a claim of its own, with a request in flight for each time in
/// `sent`, a block's into a chunk of its own.
fn put(f: &mut Fills, x: &mut Extents, stage: Stage, block: Option<u32>, path: Of<'_>, sent: Sent) {
    let (at, (origin, key)) = (f.free as usize, path);
    let asked = Asked {
        first: 0,
        len: 1,
        size: 1,
        whole: true,
    };
    let (claim, kind) = match block {
        Some(number) => {
            let Ok(Claimed::Fetch(claim, _)) = f.claims.claim(V, number, 0) else {
                panic!("a block nobody fetches, and a free claim");
            };
            let kind = Kind::Block {
                version: V,
                block: number,
                asked,
            };
            (claim, kind)
        }
        None => (f.claims.open(0).expect("a free claim").0, Kind::Sight),
    };
    let from = at * KEY_MAX as usize;
    f.keys[from..from + key.len()].copy_from_slice(key);
    let mut flown = |since| {
        let chunk = block.map(|_| x.take().expect("a free chunk"));
        Leg { chunk, since }
    };
    let slot = &mut f.slots[at];
    f.free = slot.next;
    (slot.stage, slot.claim, slot.kind) = (stage, claim, kind);
    slot.legs = sent.map(|time| time.map(&mut flown));
    (slot.origin, slot.key_len) = (origin, key.len() as u32);
    (slot.before, slot.next) = (NONE, NONE);
    list(f, at);
}

/// The fetch written to slot `at` is counted, and in the list of its
/// stage: one that waits is the last to; a block in flight asked for
/// once is the latest of those; a late one's claim has ended.
fn list(f: &mut Fills, at: usize) {
    let (slot, new) = (f.slots[at], at as u32);
    let once = slot.kind != Kind::Sight && slot.legs[1].is_none();
    match slot.stage {
        Free => panic!("a fetch is in no free slot"),
        Waiting => {
            match f.room.1 {
                NONE => f.room.0 = new,
                last => f.slots[last as usize].next = new,
            }
            (f.room.1, f.queued) = (new, f.queued + 1);
        }
        Running => {
            let both = slot.legs[0].is_some() && slot.legs[1].is_some();
            (f.flying, f.extras) = (f.flying + 1, f.extras + u32::from(both));
            if once {
                match f.young.1 {
                    NONE => f.young.0 = new,
                    last => f.slots[last as usize].next = new,
                }
                (f.slots[at].young, f.slots[at].before) = (true, f.young.1);
                f.young.1 = new;
            }
        }
        Late => {
            assert!(f.claims.end(slot.claim, Outcome::Filled));
            f.extras += 1;
        }
    }
}

/// Fills of five fetches at once, two that wait and two second
/// requests, beside eight chunks. Of the path `a`: slot 0 fetches
/// block 0, asked for once at 10; slot 1 block 1, asked at 5 and, being
/// slow, again at 30; slot 2 is late, block 2 brought by its first
/// request and the second in flight; slot 4 fetches block 3, asked for
/// once at 20. Slot 3 is the first sight of `b`, in flight. Slot 5, a
/// block of `c`, waits, and slot 6, the first sight of `c`, behind it.
/// Slots 7 and 8 are free, in that order.
fn books() -> (Fills, Extents) {
    let sizes = FillSizes::new(5, 16).with_room(2).with_races(2);
    let mut f = Fills::new(sizes.with_key_max(KEY_MAX));
    let mut x = Extents::new(BufId::new(0), 8);
    let fetches: [(Stage, Option<u32>, Of<'_>, Sent); 7] = [
        (Running, Some(0), A, [Some(10), None]),
        (Running, Some(1), A, [Some(5), Some(30)]),
        (Late, Some(2), A, [None, Some(25)]),
        (Running, None, (0, b"b"), [Some(15), None]),
        (Running, Some(3), A, [Some(20), None]),
        (Waiting, Some(4), (0, b"c"), [None; 2]),
        (Waiting, None, (0, b"c"), [None; 2]),
    ];
    for (stage, block, path, sent) in fetches {
        put(&mut f, &mut x, stage, block, path, sent);
    }
    (f, x)
}

/// What the check says of the books after `change`.
fn after(change: impl FnOnce(&mut Fills, &mut Extents)) -> Option<&'static str> {
    let (mut f, mut x) = books();
    change(&mut f, &mut x);
    f.audit(&x).err().map(|broken| broken.what())
}

/// The chunk request `leg` of the fetch in slot `at` lands in.
fn chunk(f: &mut Fills, (at, leg): (usize, usize)) -> &mut Option<Extent> {
    let leg = f.slots[at].legs[leg].as_mut();
    &mut leg.expect("a request in flight").chunk
}

/// A request sent at 50, into a chunk of its own.
fn leg(x: &mut Extents) -> Option<Leg> {
    let (chunk, since) = (x.take(), 50);
    Some(Leg { chunk, since })
}

#[test]
fn books_as_the_calls_leave_them_agree() {
    assert_eq!(after(|_, _| {}), None);
    let (fills, holds) = books();
    assert_eq!(
        (fills.in_flight(), fills.queued(), fills.racing()),
        (4, 2, 2)
    );
    assert_eq!((fills.held().count(), holds.free_count()), (5, 3));
    assert_eq!((fills.free, fills.room, fills.young), (7, (5, 6), (0, 4)));
    assert!(!fills.at_rest());
    // With no fetch; and with one in every slot, as many of each kind
    // as planned. The first request for block 1 gave nothing: the
    // second is the fetch now, and no request beside one.
    let none = Fills::new(FillSizes::new(1, 1));
    assert_eq!(none.audit(&Extents::new(BufId::new(0), 1)), Ok(()));
    let full = |f: &mut Fills, x: &mut Extents| {
        (f.slots[1].legs[0], f.extras) = (None, 1);
        put(f, x, Running, None, (1, b"b"), ONCE);
        put(f, x, Late, Some(9), A, ONCE);
        assert_eq!((f.free, f.flying, f.queued, f.extras), (NONE, 5, 2, 2));
    };
    assert_eq!(after(full), None);
}

#[test]
fn broken_claims_are_told_as_the_claims_tell_them() {
    assert_eq!(after(|f, _| f.claims.waiting += 1), Some(check::COUNTS));
}

#[test]
fn a_fetch_has_the_requests_of_its_stage() {
    // A free slot and a fetch that waits have none in flight, and are
    // not among those asked for once.
    for at in [7, 5] {
        for nth in [0, 1] {
            assert_eq!(after(|f, x| f.slots[at].legs[nth] = leg(x)), Some(LEGS));
        }
        assert_eq!(after(|f, _| f.slots[at].young = true), Some(LEGS), "{at}");
    }
    // One in flight has one at least: a sight, and a block.
    assert_eq!(after(|f, _| f.slots[3].legs = [None; 2]), Some(LEGS));
    let none = |f: &mut Fills, _: &mut Extents| (f.slots[1].legs, f.extras) = ([None; 2], 1);
    assert_eq!(after(none), Some(LEGS));
    // A late one has one, and is not asked again.
    assert_eq!(after(|f, x| f.slots[2].legs[0] = leg(x)), Some(LEGS));
    assert_eq!(after(|f, _| f.slots[2].legs = [None; 2]), Some(LEGS));
    assert_eq!(after(|f, _| f.slots[2].young = true), Some(LEGS));
    // Asked for once is a block whose first request is in flight alone:
    // no sight, no block asked twice, none whose second is the fetch.
    assert_eq!(after(|f, _| f.slots[3].young = true), Some(LEGS));
    assert_eq!(after(|f, _| f.slots[1].young = true), Some(LEGS));
    assert_eq!(after(|f, x| f.slots[0].legs[1] = leg(x)), Some(LEGS));
    assert_eq!(after(|f, _| f.slots[0].legs.swap(0, 1)), Some(LEGS));
    // Only a block is asked a second time: a sight has one request in
    // flight, and none that outlives it.
    let twice = |f: &mut Fills, _: &mut Extents| {
        (f.slots[3].legs[1], f.extras) = (f.slots[3].legs[0], f.extras + 1);
    };
    assert_eq!(after(twice), Some(LEGS));
    let late = |f: &mut Fills, _: &mut Extents| {
        (f.slots[2].kind, f.slots[2].legs[1]) = (f.slots[3].kind, f.slots[3].legs[0]);
    };
    assert_eq!(after(late), Some(LEGS));
    // A block in flight need not be among them: it was due, and its
    // second request could not be sent.
    assert_eq!(after(|f, _| f.unage(0)), None);
    assert_eq!(after(|f, _| f.unage(4)), None);
}

#[test]
fn a_fetch_has_a_key_no_longer_than_the_fills_keep() {
    // In flight, late and waiting; blocks and sights.
    for at in [0, 2, 3, 5, 6] {
        assert_eq!(after(|f, _| f.slots[at].key_len = 0), Some(KEY), "{at}");
        let long = |f: &mut Fills, _: &mut Extents| f.slots[at].key_len = KEY_MAX + 1;
        assert_eq!(after(long), Some(KEY), "slot {at}");
        // The longest the fills keep is a key.
        for len in [KEY_MAX, KEY_MAX - 1] {
            assert_eq!(after(|f, _| f.slots[at].key_len = len), None, "{at}");
        }
    }
}

#[test]
fn a_request_for_a_block_lands_in_a_chunk_that_is_held_and_one_for_a_path_in_none() {
    assert_eq!(after(|f, x| *chunk(f, (3, 0)) = x.take()), Some(CHUNK));
    // Each request for a block in flight: of a fetch asked for once,
    // of one asked twice, of a late one.
    for of in [(0, 0), (1, 0), (1, 1), (2, 1), (4, 0)] {
        assert_eq!(after(|f, _| *chunk(f, of) = None), Some(CHUNK), "{of:?}");
        // Let go of, and free.
        let released = |f: &mut Fills, x: &mut Extents| {
            assert_eq!(x.release(chunk(f, of).unwrap()), Ok(true));
        };
        assert_eq!(after(released), Some(CHUNK), "{of:?}");
        // Let go of and taken again: the buffer is held, and not by
        // what the request names.
        let retaken = |f: &mut Fills, x: &mut Extents| {
            let was = chunk(f, of).unwrap();
            assert_eq!(x.release(was), Ok(true));
            let now = x.take().unwrap();
            assert!(now.buf() == was.buf() && now != was);
        };
        assert_eq!(after(retaken), Some(CHUNK), "{of:?}");
        // Held once more, by a reader, the chunk is still the request's.
        let read = |f: &mut Fills, x: &mut Extents| {
            assert_eq!(x.hold(chunk(f, of).unwrap()), Ok(()));
        };
        assert_eq!(after(read), None, "{of:?}");
    }
    // A buffer that is none of the store's chunks.
    let foreign = Extents::new(BufId::new(100), 1).take();
    assert_eq!(after(|f, _| *chunk(f, (0, 0)) = foreign), Some(CHUNK));
}

#[test]
fn no_two_requests_land_in_one_chunk() {
    // The two of one fetch; and those of two in flight, in slots next
    // to each other or not, the first request of each or the second
    // of one.
    let own = [[(1, 1), (1, 0)], [(1, 0), (0, 0)]];
    let flying = [[(4, 0), (0, 0)], [(4, 0), (1, 1)]];
    // And of two of which one is late, in the earlier slot or the later.
    let late = [[(2, 1), (0, 0)], [(4, 0), (2, 1)]];
    for [one, other] in [own, flying, late].concat() {
        let shared = |f: &mut Fills, _: &mut Extents| *chunk(f, one) = *chunk(f, other);
        assert_eq!(after(shared), Some(CHUNK), "{one:?} {other:?}");
    }
    // One more fetch, into a chunk of its own.
    assert_eq!(after(|f, x| put(f, x, Running, Some(9), A, ONCE)), None);
}

#[test]
fn a_fetch_whose_requests_wait_has_a_running_claim() {
    // In flight and waiting, a block and a sight each.
    for at in [0, 3, 5, 6] {
        let ended = |f: &mut Fills, _: &mut Extents| {
            assert!(f.claims.end(f.slots[at].claim, Outcome::Filled));
        };
        assert_eq!(after(ended), Some(CLAIM), "slot {at}");
        // A claim of the slot's last use, of a use to come, of no slot.
        for (slot, by) in [(None, u32::MAX), (None, 1), (Some(99), 0)] {
            let other = |f: &mut Fills, _: &mut Extents| {
                let was = f.slots[at].claim;
                let generation = was.generation.wrapping_add(by);
                let slot = slot.unwrap_or(was.slot);
                f.slots[at].claim = Claim { slot, generation };
            };
            assert_eq!(after(other), Some(CLAIM), "slot {at}: {slot:?} {by}");
        }
    }
}

#[test]
fn the_claim_of_a_block_s_fetch_is_the_claim_on_its_block() {
    // A block nobody claimed, in flight and waiting: another number,
    // another version.
    for (at, up, by) in [(0, 0, 70), (0, 1, 0), (5, 0, 70), (5, 1, 0)] {
        let unclaimed = |f: &mut Fills, _: &mut Extents| match &mut f.slots[at].kind {
            Kind::Block { version, block, .. } => {
                (version.0, *block) = (version.0 + up, *block + by)
            }
            Kind::Sight | Kind::Confirm { .. } => panic!("slot {at} fetches no block"),
        };
        assert_eq!(after(unclaimed), Some(CLAIM), "slot {at}: {up} {by}");
    }
    // Two fetches, each on the other's claim: two blocks in flight, a
    // block and a sight, a block in flight and one that waits.
    for (one, other) in [(0, 4), (0, 3), (4, 5)] {
        let crossed = |f: &mut Fills, _: &mut Extents| {
            let claims = (f.slots[other].claim, f.slots[one].claim);
            (f.slots[one].claim, f.slots[other].claim) = claims;
        };
        assert_eq!(after(crossed), Some(CLAIM), "slots {one} and {other}");
    }
}

#[test]
fn a_late_fetch_needs_no_claim() {
    // Its claim ended, and the answers are taken: the claim is free.
    assert_eq!(after(|f, _| while f.next_answer().is_some() {}), None);
    // Whatever its slot says of one: none, or one that is running, of
    // a fetch in an earlier slot or a later.
    let none = Claim {
        slot: 99,
        generation: 0,
    };
    assert_eq!(after(|f, _| f.slots[2].claim = none), None);
    for at in [0, 3] {
        assert_eq!(after(|f, _| f.slots[2].claim = f.slots[at].claim), None);
    }
    // Its block is fetched again beside it, on a new claim.
    assert_eq!(after(|f, x| put(f, x, Running, Some(2), A, ONCE)), None);
}

#[test]
fn no_two_fetches_wait_on_one_claim() {
    // Slot `twin` is of what slot `one` is of, on its claim; the claim
    // it had is running still, so the fetches are as many as the
    // claims. In flight and waiting in each order, blocks and sights.
    for (one, twin) in [(0, 4), (0, 5), (5, 0), (5, 6), (3, 6), (6, 3), (3, 5)] {
        let twice = |f: &mut Fills, _: &mut Extents| {
            (f.slots[twin].claim, f.slots[twin].kind) = (f.slots[one].claim, f.slots[one].kind);
        };
        assert_eq!(after(twice), Some(TWICE), "slots {one} and {twin}");
    }
}

#[test]
fn no_two_sights_of_one_path_wait_their_turn() {
    // Beside the one that waits, of `c`: another that waits, of `c`.
    let twice = |f: &mut Fills, x: &mut Extents| {
        f.sizes.room = 3;
        put(f, x, Waiting, None, (0, b"c"), [None; 2]);
    };
    assert_eq!(after(twice), Some(TWICE));
    // One sent is beside another sent, or one that waits: a request that
    // came after it was sent may need a question of its own. Of `b`,
    // whose sight is in flight, and of `c`, whose sight waits.
    let beside: [(Stage, &[u8], Sent); 3] = [
        (Running, b"b", ONCE),
        (Running, b"c", ONCE),
        (Waiting, b"b", [None; 2]),
    ];
    for (stage, key, sent) in beside {
        let other = |f: &mut Fills, x: &mut Extents| {
            f.sizes.room = 3;
            put(f, x, stage, None, (0, key), sent);
        };
        assert_eq!(after(other), None, "{stage:?} {key:?}");
    }
    // Another path: of another origin, or with another key, a longer
    // one that begins the same among them.
    let others: [Of<'_>; 4] = [(1, b"b"), (1, b"c"), (0, b"d"), (0, b"bb")];
    for path in others {
        let waits = |f: &mut Fills, x: &mut Extents| {
            f.sizes.room = 3;
            put(f, x, Waiting, None, path, [None; 2]);
        };
        assert_eq!(after(waits), None);
    }
    // A path's blocks are fetched while it is sighted: the sight in
    // the later slot, and in the earlier.
    assert_eq!(after(|f, x| put(f, x, Running, None, A, ONCE)), None);
    assert_eq!(
        after(|f, x| put(f, x, Running, Some(9), (0, b"b"), ONCE)),
        None
    );
}
