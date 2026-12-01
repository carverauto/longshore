// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The new log's own chunk, used as two halves, and what each stretch
//! of a rewrite does with what the log in use is told.

use super::{Phase, Relog};

#[test]
fn entries_go_into_one_half_of_the_chunk_behind_a_records_head() {
    let mut re = Relog::new(600, 256);
    assert_eq!((re.at, re.most, re.scan), (600, 600, 256));
    // The first half: eight bytes of head, then the entries.
    assert_eq!((re.at(1024), re.room(1024)), (8, 504));
    re.fill = 10;
    assert_eq!((re.at(1024), re.room(1024)), (18, 494));
    // The second half starts in the middle of the chunk.
    re.half = 1;
    assert_eq!((re.at(1024), re.room(1024)), (530, 494));
    re.fill = 504;
    assert_eq!(re.room(1024), 0, "a half that is full");
}

#[test]
fn each_stretch_of_a_rewrite_tells_the_new_log_in_its_own_way() {
    let mut re = Relog::new(600, 256);
    let ways = [
        (Phase::Idle, false, false),
        (Phase::Open, false, false),
        (Phase::Head, false, false),
        (Phase::Base, true, false),
        (Phase::Level, true, false),
        (Phase::Both, false, true),
        (Phase::Rename, false, true),
        (Phase::Swap, false, true),
        (Phase::Unmade, false, false),
        (Phase::Drop, false, false),
    ];
    for (phase, beside, both) in ways {
        re.phase = phase;
        assert_eq!((re.mirrors(), re.both()), (beside, both), "{phase:?}");
    }
}
