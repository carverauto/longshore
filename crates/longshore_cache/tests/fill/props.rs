// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property test (Hegel): whatever requests come, leave and fetches end,
//! in whatever order, the claims say what a plain model of them says,
//! and their books agree.
//!
//! The property draws from a seed derived from its name, so a run is the
//! same each time, and keeps no database of examples in the crate.

use crate::versions;
use hegel::generators as gs;
use hegel::TestCase;
use longshore_cache::fill::{Claim, ClaimError, Claimed, Claims, Failure, Outcome, Waiter};
use std::collections::VecDeque;

fn below(tc: &TestCase, n: u64) -> u64 {
    tc.draw(gs::integers::<u64>().min_value(0).max_value(n))
}

/// A fetch as the model keeps it: its block, its handle, and who waits.
struct Fetch {
    block: (usize, u32),
    claim: Claim,
    waits: Vec<(u64, Waiter)>,
}

#[hegel::test(derandomize = true, database = None::<String>)]
fn claims_say_what_a_model_of_them_says(tc: TestCase) {
    let (most, room) = (3, 6);
    let mut claims = Claims::new(most, room, below(&tc, 9));
    let versions = versions(2);
    let mut fetching: Vec<Fetch> = Vec::new();
    // Fetches that ended, each with its answer and those still to get it.
    let mut ended: VecDeque<(Outcome, Vec<(u64, Waiter)>)> = VecDeque::new();
    let mut gone: Vec<Waiter> = Vec::new();
    for tag in 0..below(&tc, 60) {
        let waiting = |running: &[Fetch], over: &VecDeque<(Outcome, Vec<(u64, Waiter)>)>| {
            let for_a_fetch: usize = running.iter().map(|f| f.waits.len()).sum();
            for_a_fetch + over.iter().map(|(_, waits)| waits.len()).sum::<usize>()
        };
        match below(&tc, 9) {
            0..=3 => {
                let block = (below(&tc, 1) as usize, below(&tc, 2) as u32);
                let told = claims.claim(versions[block.0], block.1, tag);
                let at = fetching.iter().position(|f| f.block == block);
                let full = waiting(&fetching, &ended) == room as usize;
                match (told, at) {
                    (Err(ClaimError::Waiters), _) => assert!(full),
                    (Err(ClaimError::Claims), None) => {
                        assert_eq!(fetching.len() + ended.len(), most as usize);
                    }
                    (Ok(Claimed::Wait(claim, waiter)), Some(at)) => {
                        assert_eq!(claim, fetching[at].claim);
                        fetching[at].waits.push((tag, waiter));
                    }
                    (Ok(Claimed::Fetch(claim, waiter)), None) => fetching.push(Fetch {
                        block,
                        claim,
                        waits: vec![(tag, waiter)],
                    }),
                    (other, _) => panic!("{other:?} for a block at {at:?}"),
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
        for fetch in &fetching {
            let (version, block) = (versions[fetch.block.0], fetch.block.1);
            assert_eq!(claims.claimed(version, block), Some(fetch.claim));
            assert_eq!(claims.waiters_of(fetch.claim) as usize, fetch.waits.len());
        }
        // One that left or was answered is in no list: it leaves no more.
        if let Some(waiter) = gone.last() {
            assert!(!claims.leave(*waiter));
        }
    }
}
