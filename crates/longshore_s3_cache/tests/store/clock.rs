// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The default policy by itself: the hand, the second chance, and what
//! becomes of a victim.

use longshore_s3_cache::store::{Clock, Fate, MemoryVictim, Placement};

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

/// The disk victims the policy names when asked for up to `most`.
fn disk_victims(clock: &mut Clock, most: usize) -> Vec<u32> {
    let mut out = vec![99; most];
    let named = clock.disk_victims(&mut out);
    out[..named].to_vec()
}

fn full_disk(disk: u32) -> Clock {
    let mut clock = Clock::with_disk(2, disk);
    for chunk in 0..disk {
        clock.on_disk_admit(chunk);
    }
    clock
}

#[test]
fn the_disk_tier_has_a_hand_of_its_own() {
    let mut clock = full_disk(4);
    assert_eq!(disk_victims(&mut clock, 2), [0, 1]);
    assert_eq!(
        disk_victims(&mut clock, 4),
        [2, 3],
        "on from where it stopped"
    );
    assert_eq!(disk_victims(&mut clock, 4), [], "each named once");
    // The memory tier's marks are its own: nothing of it was admitted.
    assert_eq!(victims(&mut clock, 2), []);
    clock.on_memory_admit(1);
    assert_eq!(victims(&mut clock, 2), [(1, Fate::Drop)]);
    assert_eq!(disk_victims(&mut clock, 4), []);
}

#[test]
fn a_block_read_on_disk_is_spared_once_and_moves_the_second_time() {
    let mut clock = full_disk(3);
    assert!(!clock.on_disk_hit(1), "the first read leaves it on disk");
    // Read since the hand passed: spared this round, named the next.
    assert_eq!(disk_victims(&mut clock, 2), [0, 2]);
    assert_eq!(disk_victims(&mut clock, 2), [1]);
    let mut twice = full_disk(3);
    assert!(!twice.on_disk_hit(1));
    assert!(twice.on_disk_hit(1), "the second moves it to memory");
    assert!(!twice.on_disk_hit(2), "each block by its own reads");
    // A chunk that took another block starts unread.
    twice.on_disk_leave(1);
    twice.on_disk_admit(1);
    assert!(!twice.on_disk_hit(1));
    assert!(twice.on_disk_hit(1));
}

#[test]
fn a_disk_chunk_that_holds_nothing_is_never_named() {
    let mut clock = full_disk(3);
    clock.on_disk_leave(0);
    assert_eq!(disk_victims(&mut clock, 3), [1, 2]);
    // Chunks the tier does not have are ignored, and never moved.
    let mut small = full_disk(2);
    for chunk in [2, u32::MAX] {
        assert!(!small.on_disk_hit(chunk));
        assert!(!small.on_disk_hit(chunk));
        small.on_disk_admit(chunk);
        small.on_disk_leave(chunk);
    }
    assert_eq!(disk_victims(&mut small, 4), [0, 1]);
    // A policy with no disk tier names no disk victim.
    assert_eq!(disk_victims(&mut Clock::new(2), 3), []);
    assert!(!Clock::new(2).on_disk_hit(0));
}

/// The chunks a planned stop is told to save, asked for `at_once` at a
/// time until none is named.
fn to_save(clock: &mut Clock, at_once: usize) -> Vec<u32> {
    let mut all = Vec::new();
    loop {
        let mut out = vec![99; at_once];
        let named = clock.memory_to_save(&mut out);
        all.extend_from_slice(&out[..named]);
        if named < at_once {
            return all;
        }
    }
}

#[test]
fn a_stop_saves_what_was_read_last_first_and_each_block_once() {
    let mut clock = full(6);
    // Chunks 1 and 4 read; then the hand passes 0 to 2, which takes the
    // second chance of chunk 1 away; then chunk 5 read.
    clock.on_memory_hit(1);
    clock.on_memory_hit(4);
    assert_eq!(victims(&mut clock, 2), [(0, Fate::Drop), (2, Fate::Drop)]);
    clock.on_memory_leave(0);
    clock.on_memory_leave(2);
    clock.on_memory_hit(5);
    // Read since the hand passed: 4 and 5. Read at all: 1. The rest: 3.
    assert_eq!(to_save(&mut clock, 1), [4, 5, 1, 3]);
    assert_eq!(to_save(&mut clock, 4), [], "each once");
    // Asked for several at a time, the same order.
    let mut again = full(4);
    again.on_memory_hit(2);
    assert_eq!(to_save(&mut again, 3), [2, 0, 1, 3]);
    assert_eq!(to_save(&mut Clock::new(0), 2), [], "a tier of no chunk");
    let mut none = [7u32; 0];
    assert_eq!(full(2).memory_to_save(&mut none), 0);
}

#[test]
fn a_stop_names_what_was_read_at_all_before_what_never_was() {
    // Chunk 2 read; then the hand passes every chunk, names the three
    // nobody read and takes the second chance of chunk 2 away. Other
    // blocks come into the three: the stop finds chunk 2 read once, and
    // not since the hand passed, and the others never.
    let mut clock = full(4);
    clock.on_memory_hit(2);
    let named = victims(&mut clock, 3);
    assert_eq!(named.iter().map(|v| v.0).collect::<Vec<u32>>(), [0, 1, 3]);
    for chunk in [0, 1, 3] {
        clock.on_memory_leave(chunk);
        clock.on_memory_admit(chunk);
    }
    assert_eq!(to_save(&mut clock, 1), [2, 0, 1, 3]);
}

#[test]
fn a_stop_comes_to_the_last_chunk_of_the_last_round() {
    // One block, never read, in the last chunk: the stop goes all three
    // rounds before it comes to it, and names it.
    let mut clock = Clock::new(4);
    clock.on_memory_admit(3);
    let mut one = [9u32];
    assert_eq!((clock.memory_to_save(&mut one), one[0]), (1, 3));
    assert_eq!(clock.memory_to_save(&mut one), 0);
}

#[test]
fn a_block_that_comes_behind_the_last_rounds_place_is_not_saved() {
    let mut clock = full(4);
    // Nothing was read: the third round is the first to name a chunk.
    let mut one = [9u32];
    assert_eq!((clock.memory_to_save(&mut one), one[0]), (1, 0));
    // A block comes into the chunk the round has passed: there is no
    // round after this one.
    clock.on_memory_leave(0);
    clock.on_memory_admit(0);
    clock.on_memory_hit(0);
    assert_eq!(to_save(&mut clock, 1), [1, 2, 3]);
    assert_eq!(to_save(&mut clock, 1), []);
}

#[test]
fn a_block_that_comes_behind_the_stops_place_waits_for_the_next_round() {
    let mut clock = Clock::new(4);
    clock.on_memory_admit(2);
    clock.on_memory_hit(2);
    // The first round is past chunk 0 when a block comes into it, read at
    // once: it is saved in the second, with what was read at all.
    let mut one = [9u32];
    assert_eq!((clock.memory_to_save(&mut one), one[0]), (1, 2));
    clock.on_memory_admit(0);
    clock.on_memory_hit(0);
    clock.on_memory_admit(3);
    assert_eq!(to_save(&mut clock, 1), [0, 3]);
    // After the last round a block that comes is not saved, and one that
    // left and came back is one that came.
    clock.on_memory_admit(1);
    clock.on_memory_leave(3);
    clock.on_memory_admit(3);
    assert_eq!(to_save(&mut clock, 2), []);
}
