// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The claims' check, shown each kind of disagreement: books no call of
//! the table leaves behind, so they are written here by hand.

use super::{CLAIM, COUNTS, FREE, KEYS, WAITERS};
use crate::fill::claims::{State, NONE};
use crate::fill::{Claims, Outcome};
use crate::store::Version;

/// Claims on two blocks: the first with two requests waiting, fetching;
/// the second with one, ended and its answer not yet taken.
fn claims() -> Claims {
    let mut claims = Claims::new(4, 6, 1);
    for (block, tag) in [(0, 1), (0, 2), (1, 3)] {
        assert!(claims.claim(Version(1), block, tag).is_ok());
    }
    let ended = claims.claimed(Version(1), 1).unwrap();
    assert!(claims.end(ended, Outcome::Filled));
    claims
}

/// What the check says of the claims after `change`.
fn after(change: impl FnOnce(&mut Claims)) -> Option<&'static str> {
    let mut claims = claims();
    change(&mut claims);
    claims.audit().err().map(|broken| broken.what())
}

#[test]
fn claims_as_their_calls_leave_them_agree() {
    assert_eq!(after(|_| {}), None);
    assert_eq!(Claims::new(1, 1, 0).audit(), Ok(()));
}

#[test]
fn a_claim_has_the_key_of_its_state() {
    // Fetching with no key; ended, or free, with one.
    assert_eq!(after(|c| c.claims[0].key = 0), Some(CLAIM));
    assert_eq!(after(|c| c.claims[1].key = 77), Some(CLAIM));
    assert_eq!(after(|c| c.claims[2].key = 77), Some(CLAIM));
    // Free, and somebody waits for it.
    let waited = |c: &mut Claims| {
        (c.claims[0].state, c.claims[0].key) = (State::Free, 0);
    };
    assert_eq!(after(waited), Some(CLAIM));
}

#[test]
fn the_waiters_of_a_claim_are_those_in_its_list() {
    assert_eq!(after(|c| c.claims[0].waiting = 1), Some(WAITERS));
    assert_eq!(after(|c| c.claims[0].waiting = 3), Some(WAITERS));
    // A waiter of another claim in the list; a list that does not end
    // where the claim says; one whose links do not go both ways.
    assert_eq!(after(|c| c.waiters[1].claim = 1), Some(WAITERS));
    assert_eq!(after(|c| c.claims[0].last = 0), Some(WAITERS));
    assert_eq!(after(|c| c.waiters[1].before = NONE), Some(WAITERS));
    assert_eq!(after(|c| c.waiters[1].next = 0), Some(WAITERS), "a ring");
}

#[test]
fn the_counts_are_those_of_the_tables() {
    assert_eq!(after(|c| c.fetching = 2), Some(COUNTS));
    assert_eq!(after(|c| c.fetching = 0), Some(COUNTS));
    assert_eq!(after(|c| c.waiting = 2), Some(COUNTS));
    assert_eq!(after(|c| c.waiting = 4), Some(COUNTS));
}

#[test]
fn the_table_of_keys_names_the_claims_that_are_fetching() {
    let named = |c: &Claims| c.index.keys.iter().position(|key| *key != 0).unwrap();
    // A key with no claim, with a claim that ended, with a free one.
    for slot in [NONE, 1, 2] {
        let astray = |c: &mut Claims| {
            let at = named(c);
            c.index.slots[at] = slot;
        };
        assert_eq!(after(astray), Some(KEYS), "slot {slot}");
    }
    // A claim behind no key; a key the claim does not have.
    let unnamed = |c: &mut Claims| {
        let at = named(c);
        (c.index.keys[at], c.index.slots[at]) = (0, NONE);
    };
    assert_eq!(after(unnamed), Some(KEYS));
    let other = |c: &mut Claims| {
        let at = named(c);
        c.index.keys[at] += 1;
    };
    assert_eq!(after(other), Some(KEYS));
    let free = |c: &mut Claims| {
        let at = c.index.keys.iter().position(|key| *key == 0).unwrap();
        c.index.slots[at] = 0;
    };
    assert_eq!(after(free), Some(KEYS), "a claim where there is no key");
}

#[test]
fn the_claims_that_ended_are_those_in_their_list() {
    // The list empty, though one ended; a claim in it that did not; a
    // last that is not the last.
    assert_eq!(after(|c| c.ended = (NONE, NONE)), Some(CLAIM));
    assert_eq!(after(|c| c.ended = (0, 0)), Some(CLAIM));
    assert_eq!(after(|c| c.ended.1 = NONE), Some(CLAIM));
    assert_eq!(after(|c| c.claims[1].next = 1), Some(CLAIM), "a ring");
}

#[test]
fn the_free_claims_and_waiters_are_those_in_no_use() {
    // A list that names one in use, that is short, that is a ring.
    assert_eq!(after(|c| c.free.0 = 0), Some(FREE));
    assert_eq!(after(|c| c.free.0 = 3), Some(FREE));
    assert_eq!(after(|c| c.claims[2].next = 2), Some(FREE));
    assert_eq!(after(|c| c.free.1 = 0), Some(FREE));
    assert_eq!(after(|c| c.free.1 = 4), Some(FREE));
    assert_eq!(after(|c| c.waiters[3].next = 3), Some(FREE));
}
