// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The modes explored: one object changed while clients read it, through
//! the cache or around it, each read placed anywhere around the change
//! (`modes_drive.rs`).
//!
//! - `through`: a client writes the object through the cache, a PUT or a
//!   DELETE, while another reads it, the cache knowing the old version;
//!   and, the cache knowing nothing, a read whose first sight may be in
//!   flight when the write lands, with a third read once the write is
//!   answered. A read that starts after the write was answered is the
//!   new version, or its 404.
//! - `validate`: the object stored anew around the cache while a read's
//!   question may be in flight; a read that starts after it is the new
//!   version.
//! - `ttl`: the same, the old version served within the period after
//!   the change, and never once it is over: a confirmation counts from
//!   when its question was sent, so no margin is allowed for its answer
//!   to come back.
//!
//! Each answer is one whole answer, with the bytes and ETag of one
//! version; the books agree after every step; and at the end nothing is
//! in flight and no chunk is held but by a block.

use crate::explore::Bounds;
use crate::modes_drive::{Call, Do, Moding, Promise, Setup, CASES};
use longshore_sim::choose::Kind;

/// One millisecond, in nanoseconds.
const MS: u64 = 1_000_000;

/// A write through the cache, while another client reads.
const THROUGH_PUT: [Do; 2] = [Do::Send(0, Call::Put), Do::Send(1, Call::Get)];
const THROUGH_DELETE: [Do; 2] = [Do::Send(0, Call::Delete), Do::Send(1, Call::Get)];
/// A read the cache knows nothing for, a write, and a read once the
/// write is done.
const THROUGH_SIGHT: [Do; 3] = [
    Do::Send(1, Call::Get),
    Do::Send(0, Call::Put),
    Do::SendAfter(2, Call::Get, 0),
];
/// A read, the object changed around the cache, and a read after.
const AROUND: [Do; 3] = [Do::Send(0, Call::Get), Do::Around, Do::Send(1, Call::Get)];
/// And, under `ttl`, one more once the period is over.
const AROUND_PERIOD: [Do; 5] = [
    Do::Send(0, Call::Get),
    Do::Around,
    Do::Send(1, Call::Get),
    Do::Wait,
    Do::Send(2, Call::Get),
];

const THROUGH_CASES: [&str; 3] = [CASES[0], CASES[1], CASES[3]];
const DELETE_CASES: [&str; 3] = [CASES[0], CASES[1], CASES[3]];
const SIGHT_CASES: [&str; 2] = [CASES[2], CASES[3]];
const VALIDATE_CASES: [&str; 3] = [CASES[0], CASES[2], CASES[3]];
const TTL_CASES: [&str; 3] = [CASES[2], CASES[3], CASES[4]];

/// The period of `ttl` here.
const PERIOD: u64 = 50 * MS;

/// What the simulator chooses on its own (how long a zero-copy send
/// keeps its buffer, and whether it reports at once) takes its usual
/// course, as in the fills' exploration: every body is sent so, and each
/// choice multiplies the runs by what changes nothing a mode sees.
fn bounds(orders: u32) -> Bounds {
    Bounds::new()
        .usual(Kind::Odds)
        .usual(Kind::Wait)
        .faults(0)
        .orders(orders)
        .depth(400)
        .timeout(crate::limit(600))
        .states(200_000_000)
}

/// `through`, the cache knowing the old version, a client writing with
/// `acts`' first call.
pub fn through(acts: &'static [Do], orders: u32) -> Moding {
    let setup = Setup {
        modes: "0: through\n",
        promise: Promise::Through(0),
        acts,
        // Confirmed by this run: a hit asks nothing.
        warm: Some(1),
        conns: 2,
        chunks: 2,
    };
    Moding::new(bounds(orders), setup)
}

/// `through`, the cache knowing nothing: a first sight in flight when
/// the write lands.
pub fn sight(orders: u32) -> Moding {
    let setup = Setup {
        warm: None,
        chunks: 3,
        ..through(&THROUGH_SIGHT, orders).setup()
    };
    Moding::new(bounds(orders), setup)
}

/// `validate`, the object changed around the cache.
pub fn validate(orders: u32) -> Moding {
    let setup = Setup {
        modes: "0: validate\n",
        promise: Promise::Validate,
        acts: &AROUND,
        warm: Some(1),
        conns: 2,
        chunks: 2,
    };
    Moding::new(bounds(orders), setup)
}

/// `ttl`, the object changed around the cache, the path confirmed
/// never: the first read asks.
pub fn ttl(orders: u32) -> Moding {
    let setup = Setup {
        modes: "0: ttl=50ms\n",
        promise: Promise::Ttl { window_ns: PERIOD },
        acts: &AROUND_PERIOD,
        warm: Some(0),
        conns: 2,
        chunks: 2,
    };
    Moding::new(bounds(orders), setup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::covered;
    use crate::explore::{explore, replay, ExploreError};
    use crate::modes_drive::FRESH;
    use crate::serving_drive::measure;

    #[test]
    fn a_run_answering_zeros_of_each_mode_settles_clean() {
        for scenario in [
            through(&THROUGH_PUT, 0),
            through(&THROUGH_DELETE, 0),
            sight(0),
            validate(0),
            ttl(0),
        ] {
            let (asked, seen) = measure(&scenario);
            let total: usize = asked.iter().sum();
            println!("{} steps, {total} decisions: {asked:?}", asked.len());
            assert!(seen.is_settled(), "{asked:?} {seen:?}");
            assert_eq!(seen.broken_bits(), 0, "{seen:?}");
        }
    }

    #[test]
    fn a_list_of_answers_that_breaks_nothing_of_the_modes_replays_clean() {
        assert!(replay(&through(&THROUGH_DELETE, 1), &[])
            .broken()
            .is_empty());
        assert!(replay(&ttl(1), &[]).broken().is_empty());
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "an exploration: run in release by scripts/test-explore.sh"
    )]
    fn a_write_through_against_a_read_reaches_its_cases() {
        let report = covered(&through(&THROUGH_PUT, 2).cases(&THROUGH_CASES));
        assert!(report.states() > 100, "{report}");
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "an exploration: run in release by scripts/test-explore.sh"
    )]
    fn a_delete_through_against_a_read_reaches_its_cases() {
        let report = covered(&through(&THROUGH_DELETE, 2).cases(&DELETE_CASES));
        assert!(report.states() > 100, "{report}");
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "an exploration: run in release by scripts/test-explore.sh"
    )]
    fn a_first_sight_in_flight_when_a_write_lands_reaches_its_cases() {
        let report = covered(&sight(1).cases(&SIGHT_CASES));
        assert!(report.states() > 100, "{report}");
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "an exploration: run in release by scripts/test-explore.sh"
    )]
    fn validate_against_a_write_around_reaches_its_cases() {
        let report = covered(&validate(2).cases(&VALIDATE_CASES));
        assert!(report.states() > 100, "{report}");
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        ignore = "an exploration: run in release by scripts/test-explore.sh"
    )]
    fn ttl_against_a_write_around_reaches_its_cases() {
        let report = covered(&ttl(1).cases(&TTL_CASES));
        assert!(report.states() > 100, "{report}");
    }

    #[test]
    #[cfg_attr(
        not(longshore_mutant = "cache_write_not_forgotten"),
        ignore = "needs --cfg longshore_mutant=\"cache_write_not_forgotten\""
    )]
    fn a_path_not_forgotten_before_a_write_is_answered_is_found() {
        // A delete answered, and a read after it served from the cache.
        let scenario = through(&THROUGH_DELETE, 0);
        let failure = explore(&scenario).unwrap_err();
        let ExploreError::Broken { property, answers } = &failure else {
            panic!("{failure}");
        };
        assert_eq!(*property, FRESH, "{failure}");
        assert!(replay(&scenario, answers).broken().contains(&FRESH));
    }
}
