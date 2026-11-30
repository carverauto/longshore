// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A policy of the test's own: what a store tells a policy, and what it
//! does with the victims one names.

use crate::shelf::Shelf;
use longshore_cache::store::{Fate, MemoryVictim, Placement};

/// What the store told the policy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Told {
    Hit(u32),
    Admit(u32),
    Leave(u32),
    /// Asked for this many victims.
    Victims(usize),
}

/// Records what it is told, and names the victims the test wrote down.
#[derive(Default)]
struct Scripted {
    told: Vec<Told>,
    /// The chunks to name at the next request.
    next: Vec<u32>,
    /// How many to say were named, if not as many as there are.
    claim: Option<usize>,
}

impl Placement for Scripted {
    fn on_memory_hit(&mut self, chunk: u32) {
        self.told.push(Told::Hit(chunk));
    }

    fn on_memory_admit(&mut self, chunk: u32) {
        self.told.push(Told::Admit(chunk));
    }

    fn on_memory_leave(&mut self, chunk: u32) {
        self.told.push(Told::Leave(chunk));
    }

    fn memory_victims(&mut self, out: &mut [MemoryVictim]) -> usize {
        self.told.push(Told::Victims(out.len()));
        let named = self.next.len().min(out.len());
        for (slot, chunk) in out.iter_mut().zip(&self.next) {
            *slot = MemoryVictim::new(*chunk, Fate::Demote);
        }
        self.next.clear();
        self.claim.take().unwrap_or(named)
    }
}

fn shelf(memory: u32) -> Shelf<Scripted> {
    Shelf::with(memory, 4, Scripted::default())
}

/// What the policy was told since the last look.
fn told(s: &mut Shelf<Scripted>) -> Vec<Told> {
    std::mem::take(&mut s.store.policy_mut().told)
}

#[test]
fn a_policy_hears_of_every_admission_read_and_departure_by_chunk_number() {
    let mut s = shelf(4);
    let v = s.learn("a", "e", 3).unwrap();
    let first = s.fill("a", v, 0).unwrap();
    let second = s.fill("a", v, 1).unwrap();
    let (one, two) = (s.number(first), s.number(second));
    assert_ne!(one, two);
    assert_eq!(told(&mut s), [Told::Admit(one), Told::Admit(two)]);
    assert!(s.has(v, 1) && s.has(v, 0) && !s.has(v, 2));
    assert_eq!(
        told(&mut s),
        [Told::Hit(two), Told::Hit(one)],
        "a miss is no hit"
    );
    assert!(s.forget("a"));
    assert_eq!(told(&mut s), [Told::Leave(one), Told::Leave(two)]);
}

#[test]
fn a_refused_block_is_not_an_admission() {
    let mut s = shelf(2);
    let v = s.learn("a", "e", 1).unwrap();
    let chunk = s.take().unwrap();
    assert!(s.insert("a", v, 5, chunk).is_err());
    assert!(s.release(chunk));
    assert_eq!(told(&mut s), []);
}

#[test]
fn a_policy_is_asked_for_victims_only_when_the_tier_is_full() {
    let mut s = shelf(2);
    let v = s.learn("a", "e", 4).unwrap();
    let first = s.fill("a", v, 0).unwrap();
    s.keep("a", v, 1);
    assert!(!told(&mut s).contains(&Told::Victims(1)), "there was room");
    let number = s.number(first);
    s.store.policy_mut().next = vec![number];
    let chunk = s.take().unwrap();
    assert_eq!(told(&mut s), [Told::Victims(1), Told::Leave(number)]);
    assert_eq!(chunk.buf(), first.buf(), "the victim's chunk");
    assert!(!s.has(v, 0) && s.has(v, 1));
    assert!(s.release(chunk));
}

#[test]
fn victims_that_hold_nothing_or_do_not_exist_are_passed_over() {
    let mut s = shelf(32);
    let v = s.learn("a", "e", 40).unwrap();
    let mut chunks = Vec::new();
    for block in 0..32 {
        chunks.push(s.fill("a", v, block).unwrap());
    }
    let _: Vec<Told> = told(&mut s);
    // A tier of 32 evicts two at a time. Neither of these holds a block.
    s.store.policy_mut().next = vec![32, u32::MAX];
    assert!(s.take().is_none(), "nothing was evicted");
    assert_eq!(told(&mut s), [Told::Victims(2)]);
    assert_eq!(s.store.memory_blocks(), 32);
    // A policy that names the same chunk twice evicts it once.
    let number = s.number(chunks[7]);
    s.store.policy_mut().next = vec![number, number];
    let chunk = s.take().unwrap();
    assert_eq!(told(&mut s), [Told::Victims(2), Told::Leave(number)]);
    assert_eq!(s.store.memory_blocks(), 31);
    assert!(s.release(chunk));
}

#[test]
fn a_policy_that_claims_more_victims_than_it_was_asked_for_is_held_to_the_batch() {
    let mut s = shelf(2);
    let v = s.learn("a", "e", 4).unwrap();
    let first = s.fill("a", v, 0).unwrap();
    let second = s.fill("a", v, 1).unwrap();
    let _: Vec<Told> = told(&mut s);
    // Asked for one, it names one and says it named five.
    s.store.policy_mut().next = vec![s.number(first)];
    s.store.policy_mut().claim = Some(5);
    let chunk = s.take().unwrap();
    assert_eq!(s.store.memory_blocks(), 1, "one evicted, and no more");
    assert!(s.has(v, 1));
    assert_eq!(chunk.buf(), first.buf());
    assert_ne!(chunk.buf(), second.buf());
    assert!(s.release(chunk));
}
