// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the fills are planned with and how they share the origin's
//! store: their tokens are theirs alone, and an operation with any
//! other is none of their fetches. And requests that leave: they are
//! not answered, and their fetch goes on.

use super::drive::{parts, Drive, WHOLE};
use super::origin::{body, STEPS};
use super::refusing::{end, refused, GONE};
use longshore_cache::fill::{FillCounts, FillError, FillSizes, Fills, Outcome};
use longshore_cache::store::Version;
use longshore_s3::report::{Expect, Limit};

const FILLED: Outcome = Outcome::Filled;
/// Where the fills' tokens begin in the tests that move them.
const BASE: u64 = 1000;

/// Fills of `sizes` beside a store that knows an object of two blocks
/// at `a`: its version, and its bytes.
fn known(sizes: FillSizes) -> (Drive, Version, Vec<u8>) {
    let (mut d, bytes) = (Drive::new(4, sizes), body(1, 2 * WHOLE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    (d, version, bytes)
}

/// A HEAD of the test's own, with `token`, runs to its end: whether the
/// fills take it for a fetch of theirs. What else ends meanwhile is
/// theirs.
fn foreign(d: &mut Drive, token: u64) -> bool {
    let limit = Limit::new(1, None);
    let asked =
        d.w.s3
            .head(&mut d.w.io, token, "x", &Expect::default(), limit);
    asked.expect("a place at the client");
    for _ in 0..STEPS {
        while let Some(done) = d.w.poll() {
            let mine = d.fills.on_done(&mut parts(&mut d.w), done);
            d.audit();
            if done.token() == token {
                return mine;
            }
            assert!(mine, "an operation that was no fetch: {done:?}");
        }
        d.w.step();
    }
    panic!("the test's own operation did not end in {STEPS} steps");
}

#[test]
fn the_fills_say_what_they_were_planned_with() {
    let sizes = FillSizes::new(3, 5)
        .with_key_max(9)
        .with_attempts(2)
        .with_within_ns(7)
        .with_token_base(40)
        .with_seed(11);
    assert_eq!(
        (sizes.fills(), sizes.token_base(), sizes.tokens()),
        (3, 40, 3)
    );
    assert_ne!(sizes, FillSizes::new(3, 5));
    assert_eq!(FillSizes::new(3, 5).token_base(), 0);
    let mut fills = Fills::new(sizes);
    assert_eq!(fills.sizes(), sizes);
    assert_eq!((fills.in_flight(), fills.waiting()), (0, 0));
    assert!(fills.at_rest() && fills.held().next().is_none());
    assert_eq!(fills.next_answer(), None);
    assert_eq!(fills.counts(), FillCounts::default());
}

#[test]
fn fills_planned_for_no_fetch_run_one_at_a_time() {
    let (mut d, _, _) = known(FillSizes::new(0, 4));
    let sizes = d.fills.sizes();
    assert_eq!((sizes.fills(), sizes.tokens()), (1, 1));
    assert!(d.want("a", 0, 1).is_ok());
    refused(&mut d, |d| {
        assert_eq!(d.want("a", 1, 2), Err(FillError::Fills));
    });
    assert_eq!(d.settle(), [(1, FILLED)]);
}

#[test]
fn fills_planned_for_no_request_let_one_wait() {
    let (mut d, _, _) = known(FillSizes::new(4, 0));
    assert_eq!(d.fills.sizes().fills(), 4);
    assert!(d.want("a", 0, 1).is_ok());
    refused(&mut d, |d| {
        assert_eq!(d.want("a", 0, 2), Err(FillError::Waiters));
    });
    assert_eq!(d.settle(), [(1, FILLED)]);
}

#[test]
fn the_fills_tokens_begin_where_they_are_told() {
    let sizes = FillSizes::new(4, 8).with_token_base(BASE);
    let (mut d, version, bytes) = known(sizes);
    // Two fetches at once: each has a token of its own, of the fills'.
    assert!(d.want("a", 1, 1).is_ok() && d.sight("p", 2).is_ok());
    let mut tokens = Vec::new();
    for _ in 0..STEPS {
        while let Some(done) = d.w.poll() {
            tokens.push(done.token());
            assert!(d.fills.on_done(&mut parts(&mut d.w), done), "{done:?}");
        }
        if d.fills.in_flight() == 0 {
            break;
        }
        d.w.step();
    }
    tokens.sort_unstable();
    assert_eq!(tokens, [BASE, BASE + 1]);
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(answers, [(1, FILLED), (2, GONE)]);
    assert_eq!(d.cached(version, 1, WHOLE).unwrap(), bytes[WHOLE..]);
}

#[test]
fn an_operation_with_no_token_of_the_fills_is_none_of_their_fetches() {
    let sizes = FillSizes::new(4, 8).with_token_base(BASE);
    let (mut d, _, _) = known(sizes);
    let counts = d.fills.counts();
    // Below the fills' tokens, and just past them: the fills have four.
    for token in [0, BASE - 1, BASE + 4, BASE + 5, u64::MAX] {
        assert!(!foreign(&mut d, token), "token {token}");
        assert!(d.fills.at_rest() && d.fills.next_answer().is_none());
        assert_eq!(d.fills.counts(), counts, "token {token}");
    }
    // Fills whose tokens begin at 0 have none below.
    let (mut low, _, _) = known(FillSizes::new(4, 8));
    for token in [4, u64::MAX] {
        assert!(!foreign(&mut low, token), "token {token}");
        assert!(low.fills.at_rest() && low.fills.next_answer().is_none());
    }
}

#[test]
fn a_token_of_the_fills_with_no_fetch_is_none_of_their_fetches() {
    let sizes = FillSizes::new(4, 8).with_token_base(BASE);
    let (mut d, version, _) = known(sizes);
    let counts = d.fills.counts();
    // No fetch is in flight: none of the four tokens is a fetch's.
    for token in BASE..BASE + 4 {
        assert!(!foreign(&mut d, token), "token {token}");
        assert!(d.fills.at_rest() && d.fills.next_answer().is_none());
        assert_eq!(d.fills.counts(), counts, "token {token}");
    }
    // One is in flight, with the first token: the next is no fetch's,
    // and the fetch ends as it would have.
    assert!(d.want("a", 0, 1).is_ok());
    assert!(!foreign(&mut d, BASE + 1));
    assert_eq!(d.fills.waiting(), 1);
    assert_eq!(d.settle(), [(1, FILLED)]);
    assert!(d.cached(version, 0, WHOLE).is_some());
}

#[test]
fn a_request_that_leaves_is_not_answered() {
    let (mut d, version, bytes) = known(FillSizes::new(4, 8));
    let before = d.w.server.requests();
    let first = d.want("a", 0, 1).unwrap();
    let second = d.want("a", 0, 2).unwrap();
    let third = d.want("a", 0, 3).unwrap();
    assert!(d.fills.leave(second));
    d.audit();
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 2));
    // It left once.
    assert!(!d.fills.leave(second));
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 2));
    // The others are answered in the order they came, by the one fetch.
    assert_eq!(d.settle(), [(1, FILLED), (3, FILLED)]);
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!(d.cached(version, 0, WHOLE).unwrap(), bytes[..WHOLE]);
    // A request that was answered waits no more.
    assert!(!d.fills.leave(first) && !d.fills.leave(third));
    d.audit();
}

#[test]
fn a_request_may_leave_when_its_fetch_has_ended() {
    let (mut d, version, _) = known(FillSizes::new(4, 8));
    let first = d.want("a", 0, 1).unwrap();
    assert!(d.want("a", 0, 2).is_ok());
    let third = d.want("a", 0, 3).unwrap();
    end(&mut d, 1);
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (0, 3));
    // Its answer is there and not yet taken: it is never given.
    assert!(d.fills.leave(first));
    d.audit();
    assert_eq!(d.fills.next_answer(), Some((2, FILLED)));
    assert!(d.fills.leave(third) && !d.fills.leave(third));
    d.audit();
    assert_eq!((d.fills.next_answer(), d.fills.waiting()), (None, 0));
    assert!(d.fills.at_rest());
    d.audit();
    assert!(d.cached(version, 0, WHOLE).is_some());
}

#[test]
fn a_fetch_nobody_waits_for_runs_to_its_end() {
    let (mut d, version, bytes) = known(FillSizes::new(4, 8));
    let (before, free) = (d.w.server.requests(), d.free_chunks());
    let only = d.want("a", 1, 1).unwrap();
    assert!(d.fills.leave(only));
    d.audit();
    // Nothing stops it: it keeps its place and its chunk.
    assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 0));
    assert_eq!((d.fills.held().count(), d.free_chunks()), (1, free - 1));
    assert!(!d.fills.at_rest());
    // The block is the cache's, and nobody is told.
    assert_eq!(d.settle(), []);
    assert_eq!((d.fills.in_flight(), d.fills.held().count()), (0, 0));
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!(d.cached(version, 1, WHOLE).unwrap(), bytes[WHOLE..]);
    assert_eq!(d.fills.counts().filled(), 2, "the sight, and the block");
}
