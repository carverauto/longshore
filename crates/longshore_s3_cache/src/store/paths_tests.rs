// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The path table against a map, and the path it gives up.

use super::Paths;
use std::collections::HashMap;

fn key(i: u64) -> Vec<u8> {
    format!("k{i}").into_bytes()
}

#[test]
fn a_path_entered_is_found_by_its_origin_and_key() {
    let mut t = Paths::new(4, (8, 64), 0);
    assert_eq!((t.len(), t.find(0, b"a")), (0, None));
    let a = t.insert(0, b"a").unwrap();
    let b = t.insert(1, b"a").unwrap();
    assert_ne!(a, b);
    assert_eq!(
        (t.find(0, b"a"), t.find(1, b"a"), t.find(2, b"a")),
        (Some(a), Some(b), None)
    );
    assert_eq!(
        (t.key(a), t.get(a).origin, t.get(b).origin),
        (&b"a"[..], 0, 1)
    );
    assert!(t.get(a).used && t.get(a).etag().is_empty());
    assert_eq!(t.len(), 2);
    t.remove(a);
    assert_eq!(
        (t.find(0, b"a"), t.find(1, b"a"), t.len()),
        (None, Some(b), 1)
    );
    assert!(!t.get(a).used);
}

#[test]
fn a_table_holds_the_paths_it_was_made_for_and_keys_that_fit() {
    let mut t = Paths::new(2, (4, 64), 0);
    assert_eq!(t.insert(0, b"12345"), None, "a key too long for a slot");
    assert!(t.insert(0, b"1234").is_some(), "one that just fits");
    assert!(t.insert(0, b"b").is_some());
    assert_eq!(t.insert(0, b"c"), None, "every slot is used");
    assert_eq!(t.len(), 2);
    let b = t.find(0, b"b").unwrap();
    t.remove(b);
    assert_eq!(
        t.insert(0, b"c"),
        Some(b),
        "the freed slot is the next given"
    );
    assert_eq!(t.key(b), b"c");
}

#[test]
fn removing_a_slot_twice_removes_it_once() {
    let mut t = Paths::new(2, (4, 64), 0);
    let a = t.insert(0, b"a").unwrap();
    let b = t.insert(0, b"b").unwrap();
    t.remove(a);
    t.remove(a);
    assert_eq!(t.len(), 1);
    assert_eq!(t.insert(0, b"c"), Some(a));
    assert_eq!(t.insert(0, b"d"), None, "one slot came free, not two");
    assert_eq!(t.find(0, b"b"), Some(b));
}

#[test]
fn a_table_agrees_with_a_map_whatever_is_entered_and_removed() {
    for seed in [0, 7, u64::MAX] {
        let mut t = Paths::new(24, (8, 64), seed);
        let mut model: HashMap<(u16, Vec<u8>), u32> = HashMap::new();
        let mut state = seed | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..3_000 {
            let path = ((next() % 2) as u16, key(next() % 30));
            match (next() % 3, model.get(&path).copied()) {
                (0, Some(slot)) => {
                    t.remove(slot);
                    let _: Option<u32> = model.remove(&path);
                }
                (_, None) => {
                    let slot = t.insert(path.0, &path.1);
                    assert_eq!(slot.is_some(), model.len() < 24, "round {round}");
                    if let Some(slot) = slot {
                        assert!(!model.values().any(|s| *s == slot), "a slot given twice");
                        let _: Option<u32> = model.insert(path, slot);
                    }
                }
                (_, Some(_)) => {}
            }
            assert_eq!(t.len(), model.len());
            for origin in 0..2 {
                for i in 0..30 {
                    let known = model.get(&(origin, key(i))).copied();
                    assert_eq!(t.find(origin, &key(i)), known, "round {round}");
                }
            }
            assert_eq!(t.iter().count(), model.len());
        }
    }
}

#[test]
fn the_path_given_up_has_no_block_in_memory_and_is_the_next_in_turn() {
    let mut t = Paths::new(4, (4, 64), 0);
    assert_eq!(t.victim(), None, "no path, none to give up");
    let slots: Vec<u32> = (0..4).map(|i| t.insert(0, &key(i)).unwrap()).collect();
    assert_eq!(slots, [0, 1, 2, 3]);
    t.get_mut(0).in_memory = 1;
    t.get_mut(2).in_memory = 2;
    assert_eq!(t.victim(), Some(1), "the first with none");
    assert_eq!(t.victim(), Some(3), "then on from there");
    assert_eq!(t.victim(), Some(1), "round again");
    t.get_mut(1).in_memory = 1;
    t.get_mut(3).in_memory = 1;
    assert_eq!(t.victim(), None, "each has a block in memory");
    t.get_mut(2).in_memory = 0;
    assert_eq!(t.victim(), Some(2));
    // A slot not in use is not a path.
    t.remove(2);
    assert_eq!(t.victim(), None);
}

#[test]
fn keys_start_their_probes_apart() {
    // 512 keys in 1024 places: thrown at random they would start at some
    // 400 of them.
    for seed in [0, 7, u64::MAX] {
        let t = Paths::new(512, (8, 64), seed);
        let homes: std::collections::HashSet<usize> = (0..512)
            .map(|i| t.hash((i % 2) as u16, &key(i / 2)))
            .collect();
        assert!(homes.len() > 300, "seed {seed:#x}: {} places", homes.len());
    }
}

#[test]
fn a_log_taken_back_puts_each_path_in_the_slot_it_had() {
    let mut t = Paths::new(4, (4, 64), 0);
    assert!(t.put(2, 0, b"a") && t.put(0, 1, b"a"));
    assert_eq!((t.find(0, b"a"), t.find(1, b"a")), (Some(2), Some(0)));
    assert_eq!(t.key(2), b"a");
    assert!(t.used(2).is_some_and(|slot| slot.origin == 0));
    assert!(t.used(1).is_none() && t.used(4).is_none() && t.used(u32::MAX).is_none());
    // Refused: a slot that is used, one there is not, a key too long,
    // and a path the table knows in another slot.
    assert!(!t.put(2, 0, b"b"));
    assert!(!t.put(4, 0, b"b"));
    assert!(!t.put(1, 0, b"12345"));
    assert!(t.put(1, 0, b"1234"), "one that just fits");
    assert!(!t.put(3, 0, b"a"));
    assert_eq!(t.find(0, b"a"), Some(2), "and nothing changed");
    // A slot named again: the path that was there is taken out first.
    assert!(t.unput(2));
    assert!(!t.unput(2) && !t.unput(3) && !t.unput(9));
    assert_eq!(t.find(0, b"a"), None);
    assert!(t.put(2, 0, b"c"));
    assert_eq!(t.find(0, b"c"), Some(2));
    // The free slots are found when the log is done: the lowest first.
    t.restack();
    assert_eq!(t.len(), 3);
    assert_eq!(t.insert(0, b"d"), Some(3));
    assert_eq!(t.insert(0, b"e"), None);
    assert!(t.unput(0) && t.unput(1));
    t.restack();
    assert_eq!((t.insert(0, b"e"), t.insert(0, b"f")), (Some(0), Some(1)));
}

#[test]
fn a_table_cleared_knows_nothing_and_gives_its_slots_again() {
    let mut t = Paths::new(3, (4, 64), 0);
    for i in 0..3 {
        assert!(t.insert(0, &key(i)).is_some());
    }
    t.get_mut(1).blocks = 2;
    assert_eq!(t.victim(), Some(0));
    t.clear();
    assert_eq!((t.len(), t.iter().count()), (0, 0));
    assert!((0..3).all(|i| t.find(0, &key(i)).is_none()));
    assert_eq!(t.victim(), None);
    let slots: Vec<u32> = (0..3).map(|i| t.insert(1, &key(i)).unwrap()).collect();
    assert_eq!(slots, [0, 1, 2]);
    assert_eq!(t.get(1).blocks, 0);
    assert_eq!(t.victim(), Some(0), "the search starts over");
}
