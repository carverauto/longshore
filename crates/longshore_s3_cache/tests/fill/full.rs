// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Fills that are full: of fetches in flight, of fetches that ended
//! with answers still to be taken, or of requests that wait. A request
//! they have no place for is refused whole, and taken when there is one.

use super::drive::{Drive, WHOLE};
use super::origin::body;
use super::refusing::{end, refused, GONE};
use longshore_s3_cache::fill::{FillError, FillSizes, Outcome};
use longshore_s3_cache::store::Version;

const FILLED: Outcome = Outcome::Filled;

/// Fills of `sizes` beside a store that knows an object of four blocks
/// at `a`: its version, and the requests the origin has received.
fn known(sizes: FillSizes) -> (Drive, Version, u64) {
    let mut d = Drive::new(4, sizes);
    let _: Vec<u8> = d.w.put("a", &body(1, 4 * WHOLE));
    let version = d.learn("a");
    let before = d.w.server.requests();
    (d, version, before)
}

/// The answers `d` settles with, by their requests' numbers.
fn sorted(d: &mut Drive) -> Vec<(u64, Outcome)> {
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    answers
}

#[test]
fn as_many_blocks_are_fetched_at_once_as_the_fills_are_planned_for() {
    let (mut d, version, before) = known(FillSizes::new(2, 16));
    assert!(d.want("a", 0, 1).is_ok() && d.want("a", 1, 2).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 2));
    // A third fetch, of a block or of a path, has no place.
    refused(&mut d, |d| {
        assert_eq!(d.want("a", 2, 3), Err(FillError::Fills));
        assert_eq!(d.sight("b", 3), Err(FillError::Fills));
    });
    // A request for a block in flight needs none: it waits.
    assert!(d.want("a", 0, 4).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 3));
    assert_eq!(sorted(&mut d), [(1, FILLED), (2, FILLED), (4, FILLED)]);
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(d.cached(version, 2, WHOLE), None);
    // With those ended there is a place again.
    assert!(d.want("a", 2, 5).is_ok());
    assert_eq!(d.settle(), [(5, FILLED)]);
    assert_eq!(d.w.server.requests(), before + 3);
    assert!(d.cached(version, 2, WHOLE).is_some());
}

#[test]
fn as_many_paths_are_sighted_at_once_as_the_fills_are_planned_for() {
    let (mut d, _, before) = known(FillSizes::new(2, 16));
    assert!(d.sight("p", 1).is_ok() && d.sight("q", 2).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 2));
    refused(&mut d, |d| {
        assert_eq!(d.sight("r", 3), Err(FillError::Fills));
        assert_eq!(d.want("a", 0, 3), Err(FillError::Fills));
    });
    // A request for a path being sighted waits for that sight.
    assert!(d.sight("p", 4).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 3));
    assert_eq!(sorted(&mut d), [(1, GONE), (2, GONE), (4, GONE)]);
    assert_eq!(d.w.server.requests(), before + 2);
    assert!(d.sight("r", 5).is_ok());
    assert_eq!(d.settle(), [(5, GONE)]);
    assert_eq!(d.w.server.requests(), before + 3);
}

#[test]
fn fetches_that_ended_keep_their_place_until_their_answers_are_taken() {
    let (mut d, version, before) = known(FillSizes::new(1, 8));
    // One fetch ends, and a second, and nobody takes an answer.
    assert!(d.want("a", 0, 1).is_ok());
    end(&mut d, 1);
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (0, 1));
    assert!(!d.fills.at_rest(), "an answer waits to be taken");
    assert!(d.sight("p", 2).is_ok());
    end(&mut d, 1);
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (0, 2));
    // Nothing is in flight, and as many ended unanswered as the fills
    // fetch at once: no third is started, of a block or of a path.
    refused(&mut d, |d| {
        assert_eq!(d.want("a", 1, 3), Err(FillError::Fills));
        assert_eq!(d.sight("q", 3), Err(FillError::Fills));
    });
    assert_eq!(d.w.server.requests(), before + 2);
    // The answers come in the order the fetches ended, and with the
    // first taken a fetch has a place.
    assert_eq!(d.fills.next_answer(), Some((1, FILLED)));
    assert!(d.want("a", 1, 3).is_ok());
    assert_eq!(d.fills.next_answer(), Some((2, GONE)));
    assert_eq!(d.fills.next_answer(), None);
    assert_eq!(d.settle(), [(3, FILLED)]);
    assert_eq!(d.w.server.requests(), before + 3);
    assert!(d.cached(version, 0, WHOLE).is_some() && d.cached(version, 1, WHOLE).is_some());
}

#[test]
fn as_many_requests_wait_as_the_fills_are_planned_for() {
    let (mut d, version, before) = known(FillSizes::new(4, 2));
    let first = d.want("a", 0, 1).unwrap();
    assert!(d.want("a", 0, 2).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 2));
    // A third cannot wait: not for the block in flight, and no fetch is
    // started for it, of another block or of a path.
    refused(&mut d, |d| {
        assert_eq!(d.want("a", 0, 3), Err(FillError::Waiters));
        assert_eq!(d.want("a", 1, 3), Err(FillError::Waiters));
        assert_eq!(d.sight("p", 3), Err(FillError::Waiters));
    });
    // One leaves, and a request is taken: a fetch is started for it.
    assert!(d.fills.leave(first));
    d.audit();
    assert!(d.want("a", 1, 4).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (2, 2));
    refused(&mut d, |d| {
        assert_eq!(d.want("a", 2, 5), Err(FillError::Waiters));
    });
    assert_eq!(sorted(&mut d), [(2, FILLED), (4, FILLED)]);
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(d.cached(version, 2, WHOLE), None);
}

#[test]
fn a_path_being_sighted_takes_as_many_requests_as_can_wait() {
    let (mut d, _, before) = known(FillSizes::new(4, 2));
    assert!(d.sight("p", 1).is_ok() && d.sight("p", 2).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 2));
    refused(&mut d, |d| {
        assert_eq!(d.sight("p", 3), Err(FillError::Waiters));
        assert_eq!(d.sight("q", 3), Err(FillError::Waiters));
    });
    assert_eq!(d.settle(), [(1, GONE), (2, GONE)]);
    assert_eq!(d.w.server.requests(), before + 1);
    // An answer that is not taken keeps its request's place.
    assert!(d.sight("p", 4).is_ok() && d.sight("q", 5).is_ok());
    end(&mut d, 2);
    refused(&mut d, |d| {
        assert_eq!(d.sight("r", 6), Err(FillError::Waiters));
    });
    assert_eq!(sorted(&mut d), [(4, GONE), (5, GONE)]);
    assert!(d.sight("r", 6).is_ok());
    assert_eq!(d.settle(), [(6, GONE)]);
}
