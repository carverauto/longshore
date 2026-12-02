// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The check, shown questions whether a path is still at a version:
//! one in flight agrees as a first sight does, with one request into no
//! chunk; two of one version of one path that wait their turn are one
//! too many, while one sent may have another beside it; and each is a
//! fetch of its own beside a sight, a block, or another version.

use super::*;

/// A question whether `path` is still at `version`, as [`put`] writes
/// a first sight of it.
fn confirm(f: &mut Fills, x: &mut Extents, stage: Stage, (path, version): (Of<'_>, Version)) {
    let at = f.free as usize;
    let sent = if stage == Running { ONCE } else { [None; 2] };
    put(f, x, stage, None, path, sent);
    f.slots[at].kind = Kind::Confirm { version };
}

/// The first free slot of [`books`], for a question to go in.
const NEXT: usize = 7;

#[test]
fn a_question_in_flight_agrees_as_a_sight_does() {
    assert_eq!(after(|f, x| confirm(f, x, Running, (A, V))), None);
    let waits = |f: &mut Fills, x: &mut Extents| {
        f.sizes.room = 3;
        confirm(f, x, Waiting, (A, V));
    };
    assert_eq!(after(waits), None);
    let (mut f, mut x) = books();
    confirm(&mut f, &mut x, Running, (A, V));
    assert_eq!((f.in_flight(), f.held().count()), (5, 5), "no chunk");
}

#[test]
fn a_question_has_one_request_into_no_chunk_and_a_running_claim() {
    let asked = |f: &mut Fills, x: &mut Extents| confirm(f, x, Running, (A, V));
    let into = |f: &mut Fills, x: &mut Extents| {
        asked(f, x);
        *chunk(f, (NEXT, 0)) = x.take();
    };
    assert_eq!(after(into), Some(CHUNK));
    let twice = |f: &mut Fills, x: &mut Extents| {
        asked(f, x);
        f.slots[NEXT].legs[1] = Some(Leg {
            chunk: None,
            since: 60,
        });
        f.extras += 1;
    };
    assert_eq!(after(twice), Some(LEGS));
    let young = |f: &mut Fills, x: &mut Extents| {
        asked(f, x);
        f.slots[NEXT].young = true;
    };
    assert_eq!(after(young), Some(LEGS));
    let late = |f: &mut Fills, x: &mut Extents| {
        asked(f, x);
        f.slots[NEXT].stage = Late;
        (f.flying, f.extras) = (f.flying - 1, f.extras + 1);
        assert!(f.claims.end(f.slots[NEXT].claim, Outcome::Filled));
    };
    assert_eq!(after(late), Some(LEGS));
    let ended = |f: &mut Fills, x: &mut Extents| {
        asked(f, x);
        assert!(f.claims.end(f.slots[NEXT].claim, Outcome::Filled));
    };
    assert_eq!(after(ended), Some(CLAIM));
}

#[test]
fn no_two_questions_of_one_version_of_one_path_wait_their_turn() {
    let twins = |f: &mut Fills, x: &mut Extents| {
        f.sizes.room = 4;
        confirm(f, x, Waiting, (A, V));
        confirm(f, x, Waiting, (A, V));
    };
    assert_eq!(after(twins), Some(TWICE));
    // One sent is beside another sent, and beside one that waits: a
    // request that came after it was sent may need its own.
    for stage in [Running, Waiting] {
        let beside = |f: &mut Fills, x: &mut Extents| {
            (f.sizes.fills, f.sizes.room) = (6, 3);
            confirm(f, x, Running, (A, V));
            confirm(f, x, stage, (A, V));
        };
        assert_eq!(after(beside), None, "{stage:?}");
    }
    // Of another version, of another path, or beside a sight of the
    // path and a fetch of its blocks: each is a fetch of its own.
    let others: [(Of<'_>, Version); 4] = [
        (A, Version(2)),
        ((1, b"a"), V),
        ((0, b"b"), V),
        ((0, b"ab"), V),
    ];
    for other in others {
        let beside = |f: &mut Fills, x: &mut Extents| {
            f.sizes.room = 4;
            confirm(f, x, Waiting, (A, V));
            confirm(f, x, Waiting, other);
        };
        assert_eq!(after(beside), None, "{other:?}");
    }
    // `c` is sighted in slot 6, waiting its turn.
    let sighted = |f: &mut Fills, x: &mut Extents| {
        f.sizes.room = 3;
        confirm(f, x, Waiting, ((0, b"c"), V));
    };
    assert_eq!(after(sighted), None);
}
