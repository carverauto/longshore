// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The fills' check of their books, shown counts and lists that
//! disagree with the table: the same books written by hand, and one
//! thing in them changed.

use super::{after, leg, put, A, ONCE};
use crate::fill::books::{BOUNDS, COUNTS, FREE, ROOM, YOUNG};
use crate::fill::fills::Stage::{Late, Running, Waiting};
use crate::fill::fills::{Fills, NONE};
use longshore_common::io::extents::Extents;

/// One of the fills' counts.
type Count = fn(&mut Fills) -> &mut u32;

#[test]
fn the_fetches_are_as_many_as_counted_and_as_claimed() {
    let counts: [Count; 3] = [|f| &mut f.flying, |f| &mut f.queued, |f| &mut f.extras];
    for (count, by) in counts.into_iter().flat_map(|c| [(c, 1), (c, u32::MAX)]) {
        let off = |f: &mut Fills, _: &mut Extents| *count(f) = count(f).wrapping_add(by);
        assert_eq!(after(off), Some(COUNTS), "by {by}");
    }
    // A claim that is running, and no fetch has it.
    assert_eq!(
        after(|f, _| assert!(f.claims.open(9).is_ok())),
        Some(COUNTS)
    );
    // A second request is counted while the first is in flight too:
    // one sent and not counted; one whose first is gone, counted still.
    let sent = |f: &mut Fills, x: &mut Extents| {
        f.unage(4);
        f.slots[4].legs[1] = leg(x);
    };
    assert_eq!(after(sent), Some(COUNTS));
    assert_eq!(after(|f, _| f.slots[1].legs[0] = None), Some(COUNTS));
    assert_eq!(
        after(|f, _| (f.slots[1].legs[0], f.extras) = (None, 1)),
        None
    );
}

#[test]
fn no_more_is_in_flight_or_waits_than_the_fills_are_planned_for() {
    // One more than planned, and counted: in flight, the second of two
    // more; waiting; late; and a second request.
    let flying = |f: &mut Fills, x: &mut Extents| {
        put(f, x, Running, Some(8), A, ONCE);
        put(f, x, Running, Some(9), A, ONCE);
    };
    assert_eq!(after(flying), Some(BOUNDS));
    assert_eq!(
        after(|f, x| put(f, x, Waiting, Some(9), A, [None; 2])),
        Some(BOUNDS)
    );
    assert_eq!(
        after(|f, x| put(f, x, Late, Some(9), A, ONCE)),
        Some(BOUNDS)
    );
    let raced = |f: &mut Fills, x: &mut Extents| {
        f.unage(4);
        (f.slots[4].legs[1], f.extras) = (leg(x), 3);
    };
    assert_eq!(after(raced), Some(BOUNDS));
    // The books as they are: over, if planned for one fewer; within,
    // if for as many or for one more.
    let planned: [(Count, u32); 3] = [
        (|f| &mut f.sizes.fills, 4),
        (|f| &mut f.sizes.room, 2),
        (|f| &mut f.sizes.races, 2),
    ];
    for (count, now) in planned {
        for (most, said) in [(now - 1, Some(BOUNDS)), (now, None), (now + 1, None)] {
            assert_eq!(after(|f, _| *count(f) = most), said, "{now}: {most}");
        }
    }
}

#[test]
fn the_free_slots_are_those_that_hold_no_fetch() {
    // A free slot the list leaves out: its first, its last, both.
    assert_eq!(after(|f, _| f.free = 8), Some(FREE));
    assert_eq!(after(|f, _| f.slots[7].next = NONE), Some(FREE));
    assert_eq!(after(|f, _| f.free = NONE), Some(FREE));
    // A slot that holds a fetch in the list: behind the free ones, and
    // in place of one, so that the list is as long as it should be.
    assert_eq!(after(|f, _| f.slots[8].next = 3), Some(FREE));
    assert_eq!(after(|f, _| f.slots[7].next = 3), Some(FREE));
    assert_eq!(after(|f, _| f.free = 6), Some(FREE));
    // A list of the free slots, each once, that does not end; a ring.
    assert_eq!(after(|f, _| f.slots[8].next = 77), Some(FREE));
    assert_eq!(after(|f, _| f.slots[8].next = 9), Some(FREE));
    assert_eq!(after(|f, _| f.slots[8].next = 7), Some(FREE), "a ring");
    assert_eq!(after(|f, _| f.slots[8].next = 8), Some(FREE), "a ring");
}

#[test]
fn the_fetches_that_wait_are_those_in_their_list() {
    // One that waits is left out: the first, the last, both.
    assert_eq!(after(|f, _| f.room.0 = 6), Some(ROOM));
    assert_eq!(after(|f, _| f.slots[5].next = NONE), Some(ROOM));
    assert_eq!(after(|f, _| f.room = (NONE, NONE)), Some(ROOM));
    // One that does not wait is in the list: behind those that do, a
    // fetch in flight or a free slot; and in place of one.
    assert_eq!(after(|f, _| f.slots[6].next = 3), Some(ROOM));
    assert_eq!(after(|f, _| f.slots[6].next = 7), Some(ROOM));
    assert_eq!(
        after(|f, _| (f.room.0, f.slots[3].next) = (3, 6)),
        Some(ROOM)
    );
    // The last is not the last of the list.
    assert_eq!(after(|f, _| f.room.1 = 5), Some(ROOM));
    assert_eq!(after(|f, _| f.room.1 = NONE), Some(ROOM));
    // A list of those that wait, each once, that does not end; a ring.
    assert_eq!(after(|f, _| f.slots[6].next = 77), Some(ROOM));
    assert_eq!(after(|f, _| f.slots[6].next = 5), Some(ROOM), "a ring");
    assert_eq!(after(|f, _| f.slots[6].next = 6), Some(ROOM), "a ring");
}

#[test]
fn the_blocks_asked_for_once_are_those_listed_oldest_first() {
    // One is left out: the first, the last, both.
    assert_eq!(
        after(|f, _| (f.young.0, f.slots[4].before) = (4, NONE)),
        Some(YOUNG)
    );
    assert_eq!(after(|f, _| f.slots[0].next = NONE), Some(YOUNG));
    assert_eq!(after(|f, _| f.young = (NONE, NONE)), Some(YOUNG));
    // One in the list is not asked for once: alone; and with another
    // that is, and is left out, so that the list is as long as it
    // should be.
    assert_eq!(after(|f, _| f.slots[4].young = false), Some(YOUNG));
    let swapped = |f: &mut Fills, x: &mut Extents| {
        put(f, x, Running, Some(9), A, ONCE);
        (f.slots[4].young, f.slots[4].next, f.young.1) = (false, NONE, 4);
    };
    assert_eq!(after(swapped), Some(YOUNG));
    // The links do not go both ways; the last is not the list's last.
    assert_eq!(after(|f, _| f.slots[4].before = NONE), Some(YOUNG));
    assert_eq!(after(|f, _| f.slots[0].before = 4), Some(YOUNG));
    assert_eq!(after(|f, _| f.young.1 = 0), Some(YOUNG));
    // A list of them, each once, that does not end; a ring.
    assert_eq!(after(|f, _| f.slots[4].next = 77), Some(YOUNG));
    assert_eq!(after(|f, _| f.slots[4].next = 0), Some(YOUNG), "a ring");
    assert_eq!(after(|f, _| f.slots[4].next = 4), Some(YOUNG), "a ring");
    // One sent before the one ahead of it; sent at the same time, it
    // is in its place.
    for (at, since, said) in [(4, 9, Some(YOUNG)), (0, 21, Some(YOUNG)), (4, 10, None)] {
        let sent =
            |f: &mut Fills, _: &mut Extents| f.slots[at].legs[0].as_mut().unwrap().since = since;
        assert_eq!(after(sent), said, "slot {at} at {since}");
    }
}
