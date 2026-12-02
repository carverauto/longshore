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

/// Three claims, in the table's first three places. On a block, with
/// two requests waiting, fetching; on another, with one, ended and its
/// answer not yet taken; on no block, with one, fetching. Two claims and
/// three waiters are free.
fn claims() -> Claims {
    let mut claims = Claims::new(5, 7, 1);
    for (block, tag) in [(0, 1), (0, 2), (1, 3)] {
        assert!(claims.claim(Version(1), block, tag).is_ok());
    }
    assert!(claims.open(4).is_ok());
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
    // Ended, or free, with a key.
    assert_eq!(after(|c| c.claims[1].key = 77), Some(CLAIM));
    assert_eq!(after(|c| c.claims[3].key = 77), Some(CLAIM));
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
    // The same of a claim on no block: its one waiter is another's.
    assert_eq!(after(|c| c.waiters[3].claim = 0), Some(WAITERS));
    assert_eq!(after(|c| c.claims[2].waiting = 0), Some(WAITERS));
}

#[test]
fn the_counts_are_those_of_the_tables() {
    // Two are fetching, one of them no block; four requests wait.
    assert_eq!(after(|c| c.fetching = 3), Some(COUNTS));
    assert_eq!(after(|c| c.fetching = 1), Some(COUNTS));
    assert_eq!(after(|c| c.waiting = 3), Some(COUNTS));
    assert_eq!(after(|c| c.waiting = 5), Some(COUNTS));
}

#[test]
fn the_table_of_keys_names_the_claims_that_fetch_a_block() {
    let named = |c: &Claims| c.index.keys.iter().position(|key| *key != 0).unwrap();
    // A key with no claim, with a claim that ended, with one that
    // fetches no block, with a free one.
    for slot in [NONE, 1, 2, 3] {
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
    // A claim where there is no key: one that fetches a block, and the
    // one that fetches none, which is under no key at all.
    for slot in [0, 2] {
        let free = |c: &mut Claims| {
            let at = c.index.keys.iter().position(|key| *key == 0).unwrap();
            c.index.slots[at] = slot;
        };
        assert_eq!(after(free), Some(KEYS), "slot {slot}");
    }
}

#[test]
fn a_key_is_where_its_probe_finds_it() {
    // The one key, moved to a slot its probe ends before: as many keys
    // as before, each naming its claim, and the claim not to be found.
    let moved = |c: &mut Claims| {
        let at = c.index.keys.iter().position(|key| *key != 0).unwrap();
        let to = (at + 2) & c.index.mask;
        assert_eq!(c.index.keys[to], 0);
        (c.index.keys[to], c.index.slots[to]) = (c.index.keys[at], c.index.slots[at]);
        (c.index.keys[at], c.index.slots[at]) = (0, NONE);
    };
    assert_eq!(after(moved), Some(KEYS));
}

#[test]
fn a_claim_that_is_fetching_has_a_key_if_the_table_of_keys_has_it() {
    // As the calls leave them, one claim is fetching with a key and one
    // with none: only the first is in the table of keys.
    let claims = claims();
    assert_eq!(claims.audit(), Ok(()));
    let keyed = |at: usize| (claims.claims[at].state, claims.claims[at].key != 0);
    assert_eq!(keyed(0), (State::Fetching, true));
    assert_eq!(keyed(2), (State::Fetching, false));
    assert_eq!(claims.index.keys.iter().filter(|key| **key != 0).count(), 1);
    // The key of a block's claim lost, though the table has it; a key
    // on the claim of no block, which the table has not.
    assert_eq!(after(|c| c.claims[0].key = 0), Some(KEYS));
    assert_eq!(after(|c| c.claims[2].key = 77), Some(KEYS));
    // With the block's claim ended only the other is fetching, and no
    // key is left: the count of keys is of the claims that have one.
    let mut alone = claims;
    let block = alone.claimed(Version(1), 0).unwrap();
    assert!(alone.end(block, Outcome::Filled));
    assert_eq!((alone.audit(), alone.fetching()), (Ok(()), 1));
    assert!(alone.index.keys.iter().all(|key| *key == 0));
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
    assert_eq!(after(|c| c.free.0 = 4), Some(FREE));
    assert_eq!(after(|c| c.claims[3].next = 3), Some(FREE));
    assert_eq!(after(|c| c.free.1 = 0), Some(FREE));
    assert_eq!(after(|c| c.free.1 = 5), Some(FREE));
    assert_eq!(after(|c| c.waiters[4].next = 4), Some(FREE));
}
