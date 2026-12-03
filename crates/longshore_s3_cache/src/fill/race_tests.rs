// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The delay a slow fetch is raced after, from the times fetches took;
//! and the list of the blocks that may be raced, which one joins as the
//! latest and leaves from anywhere.

use super::{Times, RACE_FIRST_NS, RACE_SAMPLES};
use crate::fill::claims::Claimed;
use crate::fill::fills::{Fills, Kind, Leg, Slot, Stage, NONE};
use crate::fill::judge::Asked;
use crate::fill::FillSizes;
use crate::store::Version;
use longshore_common::io::extents::Extents;
use longshore_common::io::BufId;

/// As many times as are kept.
const N: u64 = RACE_SAMPLES as u64;

/// The delay once fetches took the times `took`, in that order.
fn delay_after(took: impl IntoIterator<Item = u64>) -> u64 {
    let mut times = Times::new();
    for time in took {
        times.record(time);
    }
    times.delay()
}

#[test]
fn the_delay_is_half_a_second_until_as_many_fetches_as_are_kept_brought_a_block() {
    assert_eq!((RACE_SAMPLES, RACE_FIRST_NS), (64, 500_000_000));
    let mut times = Times::new();
    assert_eq!(times.delay(), RACE_FIRST_NS);
    for nth in 1..RACE_SAMPLES {
        times.record(7);
        assert_eq!(times.delay(), RACE_FIRST_NS, "after {nth}");
    }
    times.record(7);
    assert_eq!(times.delay(), 7, "after as many as are kept");
}

#[test]
fn the_delay_is_the_time_nine_in_ten_of_the_latest_are_no_longer_than() {
    // Of the times 1 to 64, 58 are no longer than 58, and nine in ten
    // of 64 are 57.6: 58 is the shortest that many are no longer than.
    assert_eq!(delay_after(1..=N), 58);
    let no_longer = |than: u64| (1..=N).filter(|took| *took <= than).count();
    assert!(no_longer(58) * 10 >= RACE_SAMPLES * 9);
    assert!(no_longer(57) * 10 < RACE_SAMPLES * 9);
    // In whatever order they came: the longest first, and shuffled.
    assert_eq!(delay_after((1..=N).rev()), 58);
    assert_eq!(delay_after((0..N).map(|nth| nth * 37 % N + 1)), 58);
}

#[test]
fn times_that_are_equal_count_each() {
    // As many short ones, and the rest long.
    let of = |short: u64| (0..N).map(move |nth| if nth < short { 1 } else { 9 });
    // 57 are not nine in ten: a long one is the delay. 58 are.
    for (short, delay) in [(57, 9), (58, 1), (1, 9), (63, 1)] {
        assert_eq!(delay_after(of(short)), delay, "{short} short, then long");
        assert_eq!(delay_after(of(short).rev()), delay, "long, then {short}");
    }
    for all in [7, u64::MAX] {
        assert_eq!(delay_after([all; RACE_SAMPLES]), all);
    }
}

#[test]
fn only_the_latest_times_count() {
    // Seven long ones, then 57 short: a long one is the delay. One more
    // takes the place of the oldest, a long one: 58 are short.
    let mut times = Times::new();
    for took in [9; 7].into_iter().chain([1; 57]) {
        times.record(took);
    }
    assert_eq!(times.delay(), 9);
    times.record(1);
    assert_eq!(times.delay(), 1);
    // And a long one that of the next, a long one: nothing changes.
    times.record(9);
    assert_eq!(times.delay(), 1);
}

#[test]
fn the_times_kept_are_the_latest_however_many_came_before() {
    // After each round of as many as are kept, the round's alone.
    let mut times = Times::new();
    for round in 0..5 {
        for took in 1..=N {
            times.record(round * 100 + took);
        }
        assert_eq!(times.delay(), round * 100 + 58, "round {round}");
    }
    // Half a round on: the later half of the last, 433 to 464, and
    // 501 to 532, of which the 26th is the 58th of all.
    for took in 1..=N / 2 {
        times.record(500 + took);
    }
    assert_eq!(times.delay(), 526);
}

#[test]
fn times_are_the_same_until_one_is_recorded() {
    assert_eq!(Times::new(), Times::new());
    let mut times = Times::new();
    times.record(0);
    assert_ne!(times, Times::new());
    assert_eq!(times.delay(), Times::new().delay());
}

/// Fills with three blocks in flight, in slots 0, 1 and 2, each asked
/// for once and at the same time, 7, none listed yet, and room for one
/// second request; and the holds on their chunks.
fn flying() -> (Fills, Extents) {
    let mut f = Fills::new(FillSizes::new(3, 3).with_races(1).with_key_max(1));
    let mut x = Extents::new(BufId::new(0), 3);
    let (version, since) = (Version(1), 7);
    let asked = Asked {
        first: 0,
        len: 1,
        size: 1,
        whole: true,
    };
    for block in 0..3 {
        let Ok(Claimed::Fetch(claim, _)) = f.claims.claim(version, block, 0) else {
            panic!("a block nobody fetches, and a free claim");
        };
        let chunk = x.take();
        let slot = &mut f.slots[block as usize];
        (slot.stage, slot.claim, slot.key_len) = (Stage::Running, claim, 1);
        slot.kind = Kind::Block {
            version,
            block,
            asked,
        };
        slot.legs[0] = Some(Leg { chunk, since });
        (f.free, slot.next) = (slot.next, NONE);
        f.flying += 1;
    }
    (f, x)
}

/// The blocks that may be asked a second time are those in the slots
/// `want`, in that order: from the first by what is next, and from the
/// last by what is before. Those and no others are marked, one not
/// among them has no neighbour, and the books agree.
fn listed(f: &Fills, x: &Extents, want: &[u32]) {
    let walk = |from: u32, step: fn(&Slot) -> u32| {
        let (mut at, mut seen) = (from, Vec::new());
        while let Some(slot) = f.slots.get(at as usize) {
            assert!(seen.len() < f.slots.len(), "a ring");
            seen.push(at);
            at = step(slot);
        }
        assert_eq!(at, NONE, "a list ends with no slot");
        seen
    };
    let forth = walk(f.young.0, |slot| slot.next);
    let mut back = walk(f.young.1, |slot| slot.before);
    back.reverse();
    assert_eq!((forth.as_slice(), back.as_slice()), (want, want));
    for (at, slot) in f.slots.iter().enumerate() {
        let within = want.contains(&(at as u32));
        let alone = (slot.before, slot.next) == (NONE, NONE);
        assert_eq!((slot.young, within || alone), (within, true), "slot {at}");
    }
    assert_eq!(f.audit(x), Ok(()));
}

#[test]
fn a_block_asked_for_once_is_the_latest_listed_and_leaves_from_anywhere() {
    // Three listed, leaving in each order: the first, the middle and
    // the last of three, either of two, and the only one.
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let ((mut f, x), mut want) = (flying(), Vec::new());
        listed(&f, &x, &want);
        for at in 0..3 {
            f.age(at as usize);
            want.push(at);
            listed(&f, &x, &want);
        }
        for gone in order {
            f.unage(gone as usize);
            want.retain(|at| *at != gone);
            listed(&f, &x, &want);
        }
        assert_eq!(f.young, (NONE, NONE), "{order:?}");
    }
}

#[test]
fn the_list_is_in_the_order_the_blocks_joined_it_not_of_their_slots() {
    let (mut f, x) = flying();
    for at in [2, 0, 1] {
        f.age(at);
    }
    listed(&f, &x, &[2, 0, 1]);
    // One that leaves and joins again is the latest: from the middle,
    // from the first place, from the last.
    for (at, want) in [(0, [2, 1, 0]), (2, [1, 0, 2]), (2, [1, 0, 2])] {
        f.unage(at);
        listed(&f, &x, &want[..2]);
        f.age(at);
        listed(&f, &x, &want);
    }
}

#[test]
fn a_second_request_is_due_when_the_first_listed_has_run_for_the_delay() {
    let (mut f, x) = flying();
    assert_eq!(f.race_due_ns(), None, "none is asked for once");
    // Sent at 20 and at 30, after the block in slot 0, which is not
    // listed: the first listed counts, and the next when it has left.
    for (at, since) in [(1, 20), (2, 30)] {
        f.slots[at].legs[0].as_mut().unwrap().since = since;
        f.age(at);
    }
    listed(&f, &x, &[1, 2]);
    assert_eq!(f.race_due_ns(), Some(20 + RACE_FIRST_NS));
    // The delay is the one the times give.
    for _ in 0..RACE_SAMPLES {
        f.times.record(5);
    }
    assert_eq!(f.race_due_ns(), Some(25));
    f.unage(1);
    assert_eq!(f.race_due_ns(), Some(35));
    // A time past the clock's last is its last.
    f.slots[2].legs[0].as_mut().unwrap().since = u64::MAX - 1;
    assert_eq!(f.race_due_ns(), Some(u64::MAX));
    // With as many second requests in flight as planned, none is due.
    f.extras = 1;
    assert_eq!(f.race_due_ns(), None);
}
