// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the fills are planned with and how they share the origin's
//! store: their tokens are theirs alone, two a place in their table,
//! and an operation with any other, or with one of theirs that no
//! request of theirs was sent with, is none of their fetches. And
//! requests that leave: they are not answered, and their fetch goes on.

use super::drive::{parts, Drive, WHOLE};
use super::origin::{body, STEPS};
use super::refusing::{end, refused, GONE};
use longshore_s3::report::{Expect, Limit};
use longshore_s3::s3::Done;
use longshore_s3_cache::fill::{FillCounts, FillError, FillSizes, Fills, Outcome, RACE_FIRST_NS};
use longshore_s3_cache::store::Version;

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

/// A HEAD of the test's own, with `token`, run to its end at the
/// origin's store while the fills have nothing there: the operation
/// that ended, which the fills have not been told of.
fn own(d: &mut Drive, token: u64) -> Done {
    assert_eq!((d.fills.in_flight(), d.fills.racing()), (0, 0));
    let limit = Limit::new(1, None);
    let asked = d.w.origins[0].head(&mut d.w.io, token, "x", &Expect::default(), limit);
    asked.expect("a place at the client");
    let done = d.w.done();
    assert_eq!(done.token(), token);
    done
}

/// Everything the fills say of themselves, and the chunks nobody holds.
fn state(d: &Drive) -> (FillCounts, [u32; 4], [usize; 2], bool) {
    let f = &d.fills;
    let flying = [f.in_flight(), f.queued(), f.racing(), f.waiting()];
    let chunks = [f.held().count(), d.free_chunks()];
    (f.counts(), flying, chunks, f.at_rest())
}

/// Whether the fills take `done` for a request of theirs. If they do
/// not, nothing of theirs changed.
fn taken(d: &mut Drive, done: &Done) -> bool {
    let before = state(d);
    let mine = d.fills.on_done(&mut parts(&mut d.w), *done);
    d.audit();
    assert!(mine || state(d) == before, "{done:?} was not theirs");
    mine
}

/// Whether the fills, with nothing in flight, take an operation of the
/// test's own with `token` for a request of theirs.
fn foreign(d: &mut Drive, token: u64) -> bool {
    let done = own(d, token);
    let mine = taken(d, &done);
    assert!(mine || d.fills.at_rest() && d.fills.next_answer().is_none());
    mine
}

#[test]
fn the_fills_say_what_they_were_planned_with() {
    let sizes = FillSizes::new(3, 5)
        .with_key_max(9)
        .with_attempts(2)
        .with_within_ns(7)
        .with_token_base(40)
        .with_seed(11);
    // Two tokens a fetch in flight: one for it, one for its second.
    let planned = |s: FillSizes| (s.fills(), s.requests(), s.tokens());
    assert_eq!((planned(sizes), sizes.token_base()), ((3, 3, 6), 40));
    assert_ne!(sizes, FillSizes::new(3, 5));
    assert_eq!(FillSizes::new(3, 5).token_base(), 0);
    // A fetch that waits has a place, and so two tokens, and is no
    // request at an origin's store. A second fetch of a slow one is a
    // request, and has a place: the one its fetch leaves it in.
    assert_eq!(planned(sizes.with_room(4)), (3, 3, 14));
    assert_eq!(planned(sizes.with_races(2)), (3, 5, 10));
    let both = sizes.with_room(4).with_races(2);
    assert_eq!(planned(both), (3, 5, 18));
    assert!(both != sizes && both.with_room(0).with_races(0) == sizes);
    for plan in [sizes, both] {
        let mut fills = Fills::new(plan);
        assert_eq!(fills.sizes(), plan);
        assert_eq!((fills.in_flight(), fills.waiting()), (0, 0));
        assert_eq!((fills.queued(), fills.racing()), (0, 0));
        assert_eq!(fills.race_after_ns(), RACE_FIRST_NS);
        assert!(fills.at_rest() && fills.held().next().is_none());
        assert_eq!(fills.next_answer(), None);
        assert_eq!(fills.counts(), FillCounts::default());
    }
}

#[test]
fn fills_planned_for_no_fetch_run_one_at_a_time() {
    let (mut d, _, _) = known(FillSizes::new(0, 4));
    let sizes = d.fills.sizes();
    assert_eq!((sizes.fills(), sizes.requests(), sizes.tokens()), (1, 1, 2));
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
    // Two fetches at once: each has a token of its own, of the fills',
    // the first of the two its place has. Neither is asked a second
    // time, so no operation has the second.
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
    assert_eq!(tokens, [BASE, BASE + 2]);
    assert_eq!(sizes.tokens(), 8);
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(answers, [(1, FILLED), (2, GONE)]);
    assert_eq!(d.cached(version, 1, WHOLE).unwrap(), bytes[WHOLE..]);
}

#[test]
fn an_operation_with_no_token_of_the_fills_is_none_of_their_fetches() {
    // Four fetches, and so eight tokens; one fetch, three that wait
    // and two second fetches, and so twelve.
    let roomy = FillSizes::new(1, 8).with_room(3).with_races(2);
    for (plan, tokens) in [(FillSizes::new(4, 8), 8), (roomy, 12)] {
        let sizes = plan.with_token_base(BASE);
        assert_eq!(sizes.tokens(), tokens);
        let (mut d, _, _) = known(sizes);
        // Below the fills' tokens, and from one past the last of them.
        let past = BASE + tokens;
        for token in [0, BASE - 2, BASE - 1, past, past + 1, u64::MAX] {
            assert!(!foreign(&mut d, token), "token {token} of {tokens}");
        }
        // Fills whose tokens begin at 0 have none below.
        let (mut low, _, _) = known(plan);
        for token in [tokens, tokens + 1, u64::MAX - 1, u64::MAX] {
            assert!(!foreign(&mut low, token), "token {token} of {tokens}");
        }
    }
}

#[test]
fn a_token_of_the_fills_with_no_fetch_is_none_of_their_fetches() {
    let sizes = FillSizes::new(4, 8).with_token_base(BASE);
    let (mut d, version, _) = known(sizes);
    // No fetch is in flight: none of the eight tokens is a request's.
    for token in BASE..BASE + sizes.tokens() {
        assert!(!foreign(&mut d, token), "token {token}");
    }
    // Operations of the test's own that ended with tokens of the first
    // two places, the fills not yet told.
    let ended = [1, 2, 3].map(|nth| own(&mut d, BASE + nth));
    // One fetch is in flight, in the first place, asked for once: its
    // request has the place's first token.
    assert!(d.want("a", 0, 1).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.racing()), (1, 0));
    // The place's second token is that of a second request, which was
    // not sent; the next place has no fetch. Neither is a request's,
    // and the fetch goes on as it was.
    for done in ended {
        assert!(!taken(&mut d, &done), "{done:?}");
        assert_eq!((d.fills.in_flight(), d.fills.waiting()), (1, 1));
    }
    let mut tokens = Vec::new();
    for _ in 0..STEPS {
        while let Some(done) = d.w.poll() {
            tokens.push(done.token());
            assert!(taken(&mut d, &done), "{done:?}");
        }
        if d.fills.in_flight() == 0 {
            break;
        }
        d.w.step();
    }
    assert_eq!(tokens, [BASE], "the request was sent with the first");
    assert_eq!(d.settle(), [(1, FILLED)]);
    assert!(d.cached(version, 0, WHOLE).is_some());
}

#[test]
fn a_fetch_that_waits_has_sent_nothing_and_neither_token_is_a_request_s() {
    let sizes = FillSizes::new(1, 8).with_room(2).with_token_base(BASE);
    let (mut d, version, _) = known(sizes);
    let ended = [0, 1, 2, 3, 4, 5].map(|nth| own(&mut d, BASE + nth));
    // One in flight, in the first place; one that waits, in the second.
    assert!(d.want("a", 0, 1).is_ok() && d.want("a", 1, 2).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.queued()), (1, 1));
    // Only the first token of the first place is a request's, and that
    // request has not ended: it is not handed over here.
    for done in &ended[1..] {
        assert!(!taken(&mut d, done), "{done:?}");
        assert_eq!((d.fills.in_flight(), d.fills.queued()), (1, 1));
    }
    assert_eq!(d.settle(), [(1, FILLED), (2, FILLED)]);
    assert!(d.cached(version, 0, WHOLE).is_some() && d.cached(version, 1, WHOLE).is_some());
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
