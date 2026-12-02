// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The check, shown spoiled sights: only a first sight in flight is
//! spoiled; and another sight of its path beside it, spoiled or not, is
//! not one too many.

use super::*;
use crate::fill::books::SPOILED;

/// Slot 3 of [`books`] is the first sight of `b`, in flight.
const SIGHT: usize = 3;
/// The first free slot of [`books`].
const NEXT: usize = 7;

#[test]
fn a_sight_in_flight_may_be_spoiled_and_nothing_else() {
    assert_eq!(after(|f, _| f.slots[SIGHT].spoiled = true), None);
    // A block in flight, a sight that waits, a free slot.
    for at in [0, 6, NEXT] {
        assert_eq!(
            after(|f, _| f.slots[at].spoiled = true),
            Some(SPOILED),
            "{at}"
        );
    }
    let question = |f: &mut Fills, _: &mut Extents| {
        f.slots[SIGHT].kind = Kind::Confirm { version: V };
        f.slots[SIGHT].spoiled = true;
    };
    assert_eq!(after(question), Some(SPOILED));
}

#[test]
fn a_sight_in_flight_spoiled_or_not_may_have_another_beside_it() {
    let again = |f: &mut Fills, x: &mut Extents| put(f, x, Running, None, (0, b"b"), ONCE);
    assert_eq!(after(again), None);
    let spoiled = |f: &mut Fills, x: &mut Extents| {
        f.slots[SIGHT].spoiled = true;
        again(f, x);
    };
    assert_eq!(after(spoiled), None);
}
