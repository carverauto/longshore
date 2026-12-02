// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One fetch a block: the first request that needs it fetches, the rest
//! wait, and each is answered once with how the fetch ended.

use crate::versions;
use longshore_s3_cache::fill::{Claim, ClaimError, Claimed, Claims, Failure, Outcome, Waiter};
use longshore_s3_cache::store::{Version, BLOCKS_MOST};

/// Claims for four blocks and eight requests, their books checked.
pub(crate) fn claims() -> Claims {
    let claims = Claims::new(4, 8, 3);
    assert_eq!(claims.audit(), Ok(()));
    assert!(claims.at_rest());
    claims
}

/// A request for block `block` of the first version a store names,
/// numbered `tag`: whether it is the one to fetch, and its claim and
/// place.
pub(crate) fn ask(claims: &mut Claims, block: u32, tag: u64) -> (bool, Claim, Waiter) {
    let told = claims.claim(v1(), block, tag).unwrap();
    assert_eq!(claims.audit(), Ok(()));
    match told {
        Claimed::Fetch(claim, waiter) => (true, claim, waiter),
        Claimed::Wait(claim, waiter) => (false, claim, waiter),
    }
}

/// The first version a store names.
pub(crate) fn v1() -> Version {
    versions(1)[0]
}

/// Every answer there is to take.
pub(crate) fn answers(claims: &mut Claims) -> Vec<(u64, Outcome)> {
    let mut all = Vec::new();
    while let Some(answer) = claims.next_answer() {
        assert_eq!(claims.audit(), Ok(()));
        all.push(answer);
        assert!(all.len() <= 8, "more answers than requests");
    }
    all
}

#[test]
fn the_first_request_for_a_block_fetches_it_and_the_rest_wait() {
    let mut c = claims();
    assert_eq!(c.claimed(v1(), 0), None);
    let (fetches, claim, first) = ask(&mut c, 0, 10);
    assert!(fetches);
    assert_eq!(c.claimed(v1(), 0), Some(claim));
    let (second, same, place) = ask(&mut c, 0, 11);
    assert!(!second, "it is being fetched");
    assert_eq!(same, claim);
    assert_ne!(place, first);
    assert!(!ask(&mut c, 0, 12).0);
    assert_eq!((c.fetching(), c.waiting(), c.waiters_of(claim)), (1, 3, 3));
    assert!(!c.at_rest());
    // Another block, and the same block of another version, are others.
    let (other, another, _) = ask(&mut c, 1, 13);
    assert!(other && another != claim);
    let later = versions(2)[1];
    assert!(matches!(c.claim(later, 0, 14), Ok(Claimed::Fetch(..))));
    assert_eq!((c.fetching(), c.waiting()), (3, 5));
    assert_eq!(c.next_answer(), None, "no fetch has ended");
}

#[test]
fn every_request_that_waited_is_answered_once_in_the_order_it_came() {
    let mut c = claims();
    let (_, claim, _) = ask(&mut c, 0, 10);
    for tag in [11, 12, 13] {
        let _: (bool, Claim, Waiter) = ask(&mut c, 0, tag);
    }
    assert!(c.end(claim, Outcome::Filled));
    assert_eq!(c.audit(), Ok(()));
    // The block is claimed no more, though answers wait to be taken.
    assert_eq!(
        (c.claimed(v1(), 0), c.fetching(), c.waiting()),
        (None, 0, 4)
    );
    assert!(!c.at_rest());
    let filled = [10, 11, 12, 13].map(|tag| (tag, Outcome::Filled));
    assert_eq!(answers(&mut c), filled);
    assert_eq!((c.waiting(), c.waiters_of(claim)), (0, 0));
    assert!(c.at_rest());
    assert_eq!(c.next_answer(), None);
}

#[test]
fn a_fetch_that_fails_is_answered_to_all_and_the_next_request_fetches_again() {
    let mut c = claims();
    let (_, claim, _) = ask(&mut c, 2, 20);
    let _: (bool, Claim, Waiter) = ask(&mut c, 2, 21);
    let why = Outcome::Failed(Failure::Origin(503));
    assert!(c.end(claim, why));
    // Before the answers are taken, and after: a request fetches anew.
    let (again, anew, _) = ask(&mut c, 2, 22);
    assert!(again && anew != claim);
    assert_eq!(answers(&mut c), [(20, why), (21, why)]);
    assert!(c.end(anew, Outcome::Failed(Failure::Body)));
    assert_eq!(answers(&mut c), [(22, Outcome::Failed(Failure::Body))]);
    assert!(ask(&mut c, 2, 23).0);
}

#[test]
fn answers_come_in_the_order_the_fetches_ended() {
    let mut c = claims();
    let (_, zero, _) = ask(&mut c, 0, 1);
    let (_, one, _) = ask(&mut c, 1, 2);
    let (_, two, _) = ask(&mut c, 2, 3);
    let _: (bool, Claim, Waiter) = ask(&mut c, 0, 4);
    let lost = Outcome::Failed(Failure::Transport);
    assert!(c.end(two, Outcome::Filled) && c.end(zero, lost));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(c.next_answer(), Some((3, Outcome::Filled)));
    // One that ends while answers are taken goes behind them.
    assert!(c.end(one, Outcome::Filled));
    assert_eq!(
        answers(&mut c),
        [(1, lost), (4, lost), (2, Outcome::Filled)]
    );
    assert!(c.at_rest());
}

#[test]
fn a_request_that_leaves_is_not_answered_and_the_fetch_goes_on() {
    let mut c = claims();
    let (_, claim, first) = ask(&mut c, 0, 1);
    let (_, _, second) = ask(&mut c, 0, 2);
    let (_, _, third) = ask(&mut c, 0, 3);
    let (_, _, fourth) = ask(&mut c, 0, 4);
    // From the middle, the front and the back of those that wait.
    for (gone, left) in [(second, 3), (first, 2), (fourth, 1)] {
        assert!(c.leave(gone));
        assert_eq!(c.audit(), Ok(()));
        assert_eq!((c.waiters_of(claim), c.waiting()), (left, left));
        assert!(!c.leave(gone), "it left once");
    }
    assert_eq!(c.claimed(v1(), 0), Some(claim), "the fetch goes on");
    // One that comes now waits behind the one that stayed.
    assert!(!ask(&mut c, 0, 5).0);
    assert!(c.end(claim, Outcome::Filled));
    assert_eq!(
        answers(&mut c),
        [(3, Outcome::Filled), (5, Outcome::Filled)]
    );
    assert!(!c.leave(third), "it was answered");
}

#[test]
fn a_fetch_nobody_waits_for_goes_on_and_ends_with_no_answer() {
    let mut c = claims();
    let (_, claim, only) = ask(&mut c, 0, 1);
    assert!(c.leave(only));
    assert_eq!((c.fetching(), c.waiting()), (1, 0));
    assert!(!c.at_rest(), "a block is being fetched");
    // A request that comes meanwhile waits for the fetch that runs.
    let (fetches, same, late) = ask(&mut c, 0, 2);
    assert!(!fetches && same == claim);
    assert!(c.leave(late));
    assert!(c.end(claim, Outcome::Filled));
    assert_eq!(c.audit(), Ok(()));
    assert!(c.at_rest());
    assert_eq!(c.next_answer(), None);
}

#[test]
fn a_request_that_leaves_before_its_answer_is_taken_gets_none() {
    let mut c = claims();
    let (_, zero, a) = ask(&mut c, 0, 1);
    let (_, _, b) = ask(&mut c, 0, 2);
    let (_, one, _) = ask(&mut c, 1, 3);
    assert!(c.end(zero, Outcome::Filled) && c.end(one, Outcome::Filled));
    // Both of the first claim leave: its answers are none, and the
    // second claim's is the next.
    assert!(c.leave(a) && c.leave(b));
    assert_eq!(c.audit(), Ok(()));
    assert!(!c.at_rest(), "a claim that ended is still to be passed");
    assert_eq!(answers(&mut c), [(3, Outcome::Filled)]);
    assert!(c.at_rest());
    assert_eq!(c.audit(), Ok(()));
}

#[test]
fn a_fetch_ends_once_and_a_handle_of_one_that_is_gone_is_refused() {
    let mut c = claims();
    let (_, old, waited) = ask(&mut c, 0, 1);
    assert!(c.end(old, Outcome::Filled));
    assert!(!c.end(old, Outcome::Filled), "it ended");
    assert_eq!(answers(&mut c), [(1, Outcome::Filled)]);
    assert!(!c.end(old, Outcome::Filled), "it is gone");
    // Its slots are used again: the old handles are of nothing.
    let (_, new, waits) = ask(&mut c, 0, 2);
    assert!(new != old && waits != waited);
    assert!(!c.end(old, Outcome::Filled) && !c.leave(waited));
    assert_eq!((c.waiters_of(old), c.waiters_of(new)), (0, 1));
    assert_eq!(c.claimed(v1(), 0), Some(new));
    assert!(c.end(new, Outcome::Filled));
    assert_eq!(answers(&mut c), [(2, Outcome::Filled)]);
}

#[test]
fn a_table_that_is_full_refuses_and_changes_nothing() {
    let mut c = claims();
    let held: Vec<Claim> = (0..4).map(|block| ask(&mut c, block, 1).1).collect();
    assert_eq!(c.claim(v1(), 4, 2), Err(ClaimError::Claims));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(
        (c.fetching(), c.waiting(), c.claimed(v1(), 4)),
        (4, 4, None)
    );
    // A claim that ended holds its place until its answers are taken.
    assert!(c.end(held[0], Outcome::Filled));
    assert_eq!(c.claim(v1(), 4, 2), Err(ClaimError::Claims));
    assert_eq!(c.next_answer(), Some((1, Outcome::Filled)));
    assert!(ask(&mut c, 4, 2).0, "its place is free");
    // Eight requests wait at most.
    for tag in 0..4 {
        assert!(!ask(&mut c, 1, 100 + tag).0);
    }
    assert_eq!(c.waiting(), 8);
    assert_eq!(c.claim(v1(), 1, 9), Err(ClaimError::Waiters));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!((c.waiting(), c.waiters_of(held[1])), (8, 5));
    // No block has a number past the most an object has.
    assert_eq!(c.claim(v1(), BLOCKS_MOST as u32, 9), Err(ClaimError::Block));
    assert_eq!(c.claimed(v1(), BLOCKS_MOST as u32), None);
}
