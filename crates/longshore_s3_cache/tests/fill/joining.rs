// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! One fetch for what is no block, the first sight of a path: whoever
//! opens the claim fetches, the rest join it by its handle, and each is
//! answered once with how the fetch ended, among the answers for blocks.

use crate::claiming::{answers, ask, claims, v1};
use crate::versions;
use longshore_s3_cache::fill::{Claim, ClaimError, Claimed, Claims, Failure, Outcome, Waiter};

/// A claim on no block, opened for the request `tag`.
fn open(claims: &mut Claims, tag: u64) -> (Claim, Waiter) {
    let opened = claims.open(tag).unwrap();
    assert_eq!(claims.audit(), Ok(()));
    opened
}

/// The request `tag` waits for `claim`.
fn join(claims: &mut Claims, claim: Claim, tag: u64) -> Waiter {
    let place = claims.join(claim, tag).unwrap();
    assert_eq!(claims.audit(), Ok(()));
    place
}

/// The counts: fetches that run, and requests that wait.
fn counts(claims: &Claims) -> (u32, u32) {
    (claims.fetching(), claims.waiting())
}

#[test]
fn those_that_join_a_claim_on_no_block_are_answered_in_the_order_they_came() {
    let mut c = claims();
    let (claim, first) = open(&mut c, 10);
    assert_eq!((counts(&c), c.waiters_of(claim)), ((1, 1), 1));
    assert!(!c.at_rest(), "a fetch runs");
    let second = join(&mut c, claim, 11);
    let third = join(&mut c, claim, 12);
    assert!(first != second && second != third && first != third);
    assert_eq!((counts(&c), c.waiters_of(claim)), ((1, 3), 3));
    assert_eq!(c.next_answer(), None, "the fetch has not ended");
    let why = Outcome::Failed(Failure::Changed);
    assert!(c.end(claim, why));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(counts(&c), (0, 3));
    assert!(!c.at_rest(), "answers wait to be taken");
    assert_eq!(answers(&mut c), [(10, why), (11, why), (12, why)]);
    assert_eq!((counts(&c), c.waiters_of(claim)), ((0, 0), 0));
    assert!(c.at_rest());
}

#[test]
fn claims_on_blocks_and_on_none_are_answered_in_the_order_they_ended() {
    let mut c = claims();
    let (sight, _) = open(&mut c, 1);
    let (_, block, _) = ask(&mut c, 0, 2);
    // A second claim on no block is another fetch, not the first again.
    let (other, _) = open(&mut c, 3);
    assert!(other != sight && other != block);
    let _: Waiter = join(&mut c, sight, 4);
    let _: (bool, Claim, Waiter) = ask(&mut c, 0, 5);
    assert_eq!(counts(&c), (3, 5));
    let unkept = Outcome::Failed(Failure::Unkept);
    let missing = Outcome::Failed(Failure::Origin(404));
    assert!(c.end(other, unkept) && c.end(block, Outcome::Filled));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(c.next_answer(), Some((3, unkept)));
    // One that ends while answers are taken goes behind them.
    assert!(c.end(sight, missing));
    assert_eq!(c.audit(), Ok(()));
    let filled = Outcome::Filled;
    assert_eq!(
        answers(&mut c),
        [(2, filled), (5, filled), (1, missing), (4, missing)]
    );
    assert!(c.at_rest());
}

#[test]
fn a_claim_on_no_block_is_under_no_key_and_stops_the_claim_of_no_block() {
    let mut c = claims();
    let (sight, _) = open(&mut c, 1);
    let (other, _) = open(&mut c, 2);
    let both = versions(2);
    for version in &both {
        for block in 0..3 {
            assert_eq!(c.claimed(*version, block), None, "block {block}");
        }
    }
    // Every block is still the first request's to fetch.
    let (fetches, block, _) = ask(&mut c, 0, 3);
    assert!(fetches && block != sight && block != other);
    assert!(matches!(c.claim(both[1], 0, 4), Ok(Claimed::Fetch(..))));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(counts(&c), (4, 4));
    // A claim on no block that ends takes no block's claim with it.
    assert!(c.end(sight, Outcome::Filled) && c.end(other, Outcome::Filled));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(c.claimed(v1(), 0), Some(block));
    assert!(c.claimed(both[1], 0).is_some_and(|held| held != block));
    // A block's claim is joined by its handle as by its block.
    let _: Waiter = join(&mut c, block, 5);
    let (again, same, _) = ask(&mut c, 0, 6);
    assert!(!again && same == block);
    assert_eq!(c.waiters_of(block), 3);
    assert!(c.end(block, Outcome::Filled));
    let filled = [1, 2, 3, 5, 6].map(|tag| (tag, Outcome::Filled));
    assert_eq!(answers(&mut c), filled);
}

#[test]
fn a_claim_that_ended_or_is_gone_is_not_joined_and_nothing_is_taken() {
    let mut c = claims();
    let (old, _) = open(&mut c, 1);
    assert!(c.end(old, Outcome::Filled));
    // Ended, its answer not yet taken.
    assert_eq!(c.join(old, 2), Err(ClaimError::Ended));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!((counts(&c), c.waiters_of(old)), ((0, 1), 1));
    assert_eq!(answers(&mut c), [(1, Outcome::Filled)]);
    // Gone: its place is free.
    assert_eq!(c.join(old, 2), Err(ClaimError::Ended));
    assert_eq!(c.audit(), Ok(()));
    assert!(c.at_rest());
    // Every place taken again, the old one too: the old handle is of
    // none of the fetches that run there now.
    let held: Vec<Claim> = (0..4).map(|tag| open(&mut c, 10 + tag).0).collect();
    assert!(held.iter().all(|new| *new != old));
    assert_eq!(c.join(old, 2), Err(ClaimError::Ended));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(counts(&c), (4, 4));
    for new in &held {
        assert_eq!(c.waiters_of(*new), 1);
    }
    // With no place to wait either, it is still the claim that is told.
    for tag in 0..4 {
        let _: Waiter = join(&mut c, held[0], 20 + tag);
    }
    assert_eq!(c.join(old, 2), Err(ClaimError::Ended));
    assert_eq!(c.join(held[0], 2), Err(ClaimError::Waiters));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!((counts(&c), c.waiters_of(held[0])), ((4, 8), 5));
}

#[test]
fn a_table_that_is_full_opens_and_joins_nothing_and_changes_nothing() {
    let mut c = claims();
    let held: Vec<Claim> = (0..4).map(|tag| open(&mut c, tag).0).collect();
    assert_eq!(c.open(9), Err(ClaimError::Claims));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(counts(&c), (4, 4));
    // A claim that ended holds its place until its answers are taken.
    assert!(c.end(held[0], Outcome::Filled));
    assert_eq!(c.open(9), Err(ClaimError::Claims));
    assert_eq!(c.next_answer(), Some((0, Outcome::Filled)));
    let (anew, _) = open(&mut c, 4);
    assert!(held.iter().all(|claim| *claim != anew), "its place is free");
    // Eight requests wait at most: no ninth joins, and none opens,
    // which is said before the claims that are all taken.
    for tag in 0..4 {
        let _: Waiter = join(&mut c, held[1], 100 + tag);
    }
    assert_eq!(c.join(held[1], 9), Err(ClaimError::Waiters));
    assert_eq!(c.open(9), Err(ClaimError::Waiters));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!((counts(&c), c.waiters_of(held[1])), ((4, 8), 5));
    // Nobody was disturbed: each is answered as it came.
    let lost = Outcome::Failed(Failure::Transport);
    assert!(c.end(held[1], lost) && c.end(anew, Outcome::Filled));
    let mut wanted = [1, 100, 101, 102, 103].map(|tag| (tag, lost)).to_vec();
    wanted.push((4, Outcome::Filled));
    assert_eq!(answers(&mut c), wanted);
}

#[test]
fn a_claim_is_not_opened_for_a_request_that_cannot_wait() {
    let mut c = claims();
    let (claim, _) = open(&mut c, 0);
    for tag in 1..8 {
        let _: Waiter = join(&mut c, claim, tag);
    }
    // Three claims are free, and no place to wait: no fetch starts.
    assert_eq!(c.open(9), Err(ClaimError::Waiters));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(counts(&c), (1, 8));
    assert_eq!(c.claim(v1(), 0, 9), Err(ClaimError::Waiters));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!((counts(&c), c.claimed(v1(), 0)), ((1, 8), None));
    // The three are free still, once requests can wait.
    assert!(c.end(claim, Outcome::Filled));
    assert_eq!(answers(&mut c).len(), 8);
    for tag in 10..14 {
        let _: (Claim, Waiter) = open(&mut c, tag);
    }
    assert_eq!(counts(&c), (4, 4));
}

#[test]
fn a_request_that_leaves_a_claim_on_no_block_is_not_answered() {
    let mut c = claims();
    let (claim, first) = open(&mut c, 1);
    let second = join(&mut c, claim, 2);
    let third = join(&mut c, claim, 3);
    assert!(c.leave(second));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!((counts(&c), c.waiters_of(claim)), ((1, 2), 2));
    assert!(!c.leave(second), "it left once");
    // One that joins now waits behind those that stayed.
    let _: Waiter = join(&mut c, claim, 4);
    assert!(c.end(claim, Outcome::Filled));
    // And one that leaves before its answer is taken gets none.
    assert!(c.leave(first));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!(
        answers(&mut c),
        [(3, Outcome::Filled), (4, Outcome::Filled)]
    );
    assert!(!c.leave(third), "it was answered");
    assert!(c.at_rest());
}

#[test]
fn a_claim_on_no_block_that_nobody_waits_for_is_freed_when_it_ends() {
    let mut c = claims();
    // The only one that waits leaves: the fetch goes on, and is joined.
    let (lone, only) = open(&mut c, 1);
    assert!(c.leave(only));
    assert_eq!(c.audit(), Ok(()));
    assert_eq!((counts(&c), c.waiters_of(lone)), ((1, 0), 0));
    assert!(!c.at_rest(), "a fetch runs");
    let late = join(&mut c, lone, 2);
    assert!(c.leave(late));
    assert!(c.end(lone, Outcome::Filled));
    assert_eq!(c.audit(), Ok(()));
    assert!(c.at_rest(), "it had no answer to give");
    assert_eq!(c.join(lone, 3), Err(ClaimError::Ended));
    // The only one leaves after the fetch ended: the claim is passed.
    let (ended, last) = open(&mut c, 4);
    assert!(c.end(ended, Outcome::Failed(Failure::Body)) && c.leave(last));
    assert_eq!(c.audit(), Ok(()));
    assert!(!c.at_rest(), "a claim that ended is still to be passed");
    assert_eq!(c.next_answer(), None);
    assert_eq!(c.audit(), Ok(()));
    assert!(c.at_rest());
    // Neither kept its place: the table holds four fetches again.
    let held: Vec<Claim> = (0..4).map(|tag| open(&mut c, 10 + tag).0).collect();
    assert!(!held.contains(&lone) && !held.contains(&ended));
    assert_eq!(counts(&c), (4, 4));
}
