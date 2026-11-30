// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The default policy by itself: the hand, the second chance, and what
//! becomes of a victim.

use longshore_cache::store::{Clock, Fate, MemoryVictim, Placement};

/// The victims the policy names when asked for up to `most`.
fn victims(clock: &mut Clock, most: usize) -> Vec<(u32, Fate)> {
    let mut out = vec![MemoryVictim::new(99, Fate::Drop); most];
    let named = clock.memory_victims(&mut out);
    out[..named].iter().map(|v| (v.chunk(), v.fate())).collect()
}

fn full(memory: u32) -> Clock {
    let mut clock = Clock::new(memory);
    for chunk in 0..memory {
        clock.on_memory_admit(chunk);
    }
    clock
}

#[test]
fn blocks_nobody_read_go_in_the_order_of_the_hand_and_are_dropped() {
    let mut clock = full(4);
    assert_eq!(victims(&mut clock, 2), [(0, Fate::Drop), (1, Fate::Drop)]);
    // The hand goes on from where it stopped.
    assert_eq!(victims(&mut clock, 1), [(2, Fate::Drop)]);
    assert_eq!(
        victims(&mut clock, 4),
        [(3, Fate::Drop)],
        "all that is left"
    );
    assert_eq!(victims(&mut clock, 4), [], "a chunk is named once");
}

#[test]
fn a_block_read_since_the_hand_passed_is_spared_once() {
    let mut clock = full(3);
    clock.on_memory_hit(0);
    assert_eq!(
        victims(&mut clock, 1),
        [(1, Fate::Drop)],
        "chunk 0 is passed over"
    );
    assert_eq!(victims(&mut clock, 1), [(2, Fate::Drop)]);
    // Its second chance is spent: the next lap takes it, and as it was
    // read since it was fetched it is worth keeping on disk.
    assert_eq!(victims(&mut clock, 1), [(0, Fate::Demote)]);
}

#[test]
fn when_every_block_was_read_the_hand_goes_round_twice() {
    let mut clock = full(3);
    for chunk in 0..3 {
        clock.on_memory_hit(chunk);
    }
    assert_eq!(
        victims(&mut clock, 2),
        [(0, Fate::Demote), (1, Fate::Demote)]
    );
    assert_eq!(victims(&mut clock, 2), [(2, Fate::Demote)]);
}

#[test]
fn a_chunk_that_took_a_new_block_starts_unread() {
    let mut clock = full(2);
    clock.on_memory_hit(0);
    clock.on_memory_leave(0);
    clock.on_memory_admit(0);
    // What the block before it was is forgotten: dropped, not demoted.
    assert_eq!(victims(&mut clock, 2), [(0, Fate::Drop), (1, Fate::Drop)]);
}

#[test]
fn a_chunk_that_holds_nothing_is_never_named() {
    let mut clock = Clock::new(4);
    assert_eq!(victims(&mut clock, 4), [], "an empty tier");
    clock.on_memory_admit(2);
    assert_eq!(victims(&mut clock, 4), [(2, Fate::Drop)]);
    clock.on_memory_admit(1);
    clock.on_memory_admit(3);
    clock.on_memory_leave(1);
    assert_eq!(
        victims(&mut clock, 4),
        [(3, Fate::Drop)],
        "the one that left is not"
    );
}

#[test]
fn a_named_victim_that_left_and_came_back_is_named_again() {
    let mut clock = full(1);
    assert_eq!(victims(&mut clock, 1), [(0, Fate::Drop)]);
    clock.on_memory_leave(0);
    clock.on_memory_admit(0);
    clock.on_memory_hit(0);
    assert_eq!(
        victims(&mut clock, 1),
        [(0, Fate::Demote)],
        "after its second chance"
    );
}

#[test]
fn a_read_of_a_chunk_that_holds_nothing_does_not_admit_it() {
    let mut clock = Clock::new(2);
    clock.on_memory_hit(0);
    assert_eq!(victims(&mut clock, 2), []);
    clock.on_memory_admit(1);
    assert_eq!(victims(&mut clock, 2), [(1, Fate::Drop)]);
}

#[test]
fn chunks_the_tier_does_not_have_are_ignored() {
    let mut clock = full(2);
    for chunk in [2, 3, u32::MAX] {
        clock.on_memory_hit(chunk);
        clock.on_memory_admit(chunk);
        clock.on_memory_leave(chunk);
    }
    assert_eq!(victims(&mut clock, 4), [(0, Fate::Drop), (1, Fate::Drop)]);
    // And a policy asked for none names none.
    assert_eq!(victims(&mut full(2), 0), []);
    assert_eq!(victims(&mut Clock::new(0), 3), [], "a tier of no chunk");
}
