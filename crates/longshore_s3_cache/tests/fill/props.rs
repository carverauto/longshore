// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property test (Hegel): whatever requests come, leave and fetches end,
//! of blocks and of no block, in whatever order, the claims say what a
//! plain model of them says, and their books agree.
//!
//! The property draws from a seed derived from its name, so a run is the
//! same each time, and keeps no database of examples in the crate.

use crate::versions;
use hegel::generators as gs;
use hegel::TestCase;
use longshore_s3_cache::fill::{Claim, ClaimError, Claimed, Claims, Failure, Outcome, Waiter};
use std::collections::VecDeque;

fn below(tc: &TestCase, n: u64) -> u64 {
    tc.draw(gs::integers::<u64>().min_value(0).max_value(n))
}

/// A fetch as the model keeps it: its block, or none for a claim on no
/// block; its handle; and who waits.
struct Fetch {
    block: Option<(usize, u32)>,
    claim: Claim,
    waits: Vec<(u64, Waiter)>,
}

/// Fetches that ended, each with its answer and those still to get it.
type Ended = VecDeque<(Outcome, Vec<(u64, Waiter)>)>;

/// Requests that wait, for a fetch or for their answer to be taken.
fn waiting(running: &[Fetch], over: &Ended) -> usize {
    let for_a_fetch: usize = running.iter().map(|f| f.waits.len()).sum();
    for_a_fetch + over.iter().map(|(_, waits)| waits.len()).sum::<usize>()
}

/// Why a request is given no place: no request can wait, which is said
/// first, or it would start a fetch and no claim is free.
fn refused(full: bool, taken: bool) -> Option<ClaimError> {
    match (full, taken) {
        (true, _) => Some(ClaimError::Waiters),
        (false, true) => Some(ClaimError::Claims),
        (false, false) => None,
    }
}

#[hegel::test(derandomize = true, database = None::<String>)]
fn claims_say_what_a_model_of_them_says(tc: TestCase) {
    let (most, room) = (3, 6);
    let mut claims = Claims::new(most, room, below(&tc, 9));
    let versions = versions(2);
    let mut fetching: Vec<Fetch> = Vec::new();
    let mut ended: Ended = VecDeque::new();
    let mut gone: Vec<Waiter> = Vec::new();
    // The handles of fetches that ended: none is joined any more.
    let mut over: Vec<Claim> = Vec::new();
    for tag in 0..below(&tc, 60) {
        let full = waiting(&fetching, &ended) == room as usize;
        let taken = fetching.len() + ended.len() == most as usize;
        match below(&tc, 12) {
            0..=3 => {
                let block = (below(&tc, 1) as usize, below(&tc, 2) as u32);
                let told = claims.claim(versions[block.0], block.1, tag);
                let at = fetching.iter().position(|f| f.block == Some(block));
                match (told, at, refused(full, at.is_none() && taken)) {
                    (Err(error), _, Some(wanted)) => assert_eq!(error, wanted),
                    (Ok(Claimed::Wait(claim, waiter)), Some(at), None) => {
                        assert_eq!(claim, fetching[at].claim);
                        fetching[at].waits.push((tag, waiter));
                    }
                    (Ok(Claimed::Fetch(claim, waiter)), None, None) => fetching.push(Fetch {
                        block: Some(block),
                        claim,
                        waits: vec![(tag, waiter)],
                    }),
                    (other, ..) => panic!("{other:?} for a block at {at:?}, full {full}"),
                }
            }
            4 | 5 if !fetching.is_empty() => {
                let fetch = fetching.remove(below(&tc, fetching.len() as u64 - 1) as usize);
                let outcome = match below(&tc, 2) {
                    0 => Outcome::Filled,
                    1 => Outcome::Failed(Failure::Body),
                    _ => Outcome::Failed(Failure::Origin(500)),
                };
                assert!(claims.end(fetch.claim, outcome));
                assert!(!claims.end(fetch.claim, outcome), "it ended once");
                over.push(fetch.claim);
                // One nobody waits for has no answer to give.
                if !fetch.waits.is_empty() {
                    ended.push_back((outcome, fetch.waits));
                }
            }
            6 => {
                // Any request that waits, for a fetch or for its answer.
                let lists = fetching.iter_mut().map(|f| &mut f.waits);
                let mut lists: Vec<_> = lists.chain(ended.iter_mut().map(|e| &mut e.1)).collect();
                lists.retain(|waits| !waits.is_empty());
                if !lists.is_empty() {
                    let list = below(&tc, lists.len() as u64 - 1) as usize;
                    let at = below(&tc, lists[list].len() as u64 - 1) as usize;
                    let (_, waiter) = lists[list].remove(at);
                    assert!(claims.leave(waiter));
                    gone.push(waiter);
                }
            }
            7 => match (claims.open(tag), refused(full, taken)) {
                (Err(error), Some(wanted)) => assert_eq!(error, wanted),
                (Ok((claim, waiter)), None) => {
                    assert!(
                        fetching.iter().all(|f| f.claim != claim),
                        "a fetch of its own"
                    );
                    fetching.push(Fetch {
                        block: None,
                        claim,
                        waits: vec![(tag, waiter)],
                    });
                }
                (other, wanted) => panic!("{other:?} for a claim on no block, not {wanted:?}"),
            },
            // By its handle, a fetch of a block as one of none.
            8 if !fetching.is_empty() => {
                let at = below(&tc, fetching.len() as u64 - 1) as usize;
                match (claims.join(fetching[at].claim, tag), refused(full, false)) {
                    (Err(error), Some(wanted)) => assert_eq!(error, wanted),
                    (Ok(waiter), None) => fetching[at].waits.push((tag, waiter)),
                    (other, wanted) => panic!("{other:?} for one more to wait, not {wanted:?}"),
                }
            }
            // A fetch that ended, its answers taken or not, or its place
            // another's since.
            9 if !over.is_empty() => {
                let at = below(&tc, over.len() as u64 - 1) as usize;
                assert_eq!(claims.join(over[at], tag), Err(ClaimError::Ended));
            }
            _ => {
                while ended.front().is_some_and(|(_, waits)| waits.is_empty()) {
                    let _: Option<(Outcome, Vec<(u64, Waiter)>)> = ended.pop_front();
                }
                let wanted = ended.front_mut().map(|(outcome, waits)| {
                    let (answered, waiter) = waits.remove(0);
                    gone.push(waiter);
                    (answered, *outcome)
                });
                // With its last answer taken a claim's place is free.
                if ended.front().is_some_and(|(_, waits)| waits.is_empty()) {
                    let _: Option<(Outcome, Vec<(u64, Waiter)>)> = ended.pop_front();
                }
                assert_eq!(claims.next_answer(), wanted);
            }
        }
        assert_eq!(claims.audit(), Ok(()));
        assert_eq!(claims.fetching() as usize, fetching.len());
        assert_eq!(claims.waiting() as usize, waiting(&fetching, &ended));
        assert_eq!(claims.at_rest(), fetching.is_empty() && ended.is_empty());
        for fetch in &fetching {
            assert_eq!(claims.waiters_of(fetch.claim) as usize, fetch.waits.len());
        }
        // A block is claimed if the model fetches it, and by that fetch:
        // a claim on no block is under none.
        for block in (0..2).flat_map(|v| (0..3).map(move |b| (v, b))) {
            let held = fetching.iter().find(|f| f.block == Some(block));
            let claimed = claims.claimed(versions[block.0], block.1);
            assert_eq!(claimed, held.map(|f| f.claim), "{block:?}");
        }
        // One that left or was answered is in no list: it leaves no more.
        if let Some(waiter) = gone.last() {
            assert!(!claims.leave(*waiter));
        }
    }
}
