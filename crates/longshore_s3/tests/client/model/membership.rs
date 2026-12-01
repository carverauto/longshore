// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The map a cache's shards, or a client's lanes, share: one thread
//! publishes, the others look, in every order the model checker reaches.
//! A thread that looks sees a map whole with the count it came with, never
//! one map's nodes and another's count; a count never goes back; and a
//! thread that looks after a publish has ended sees it.

use super::machine::model;
use longshore_s3::membership::Membership;
use longshore_s3::shards::{Node, Shards};
use std::sync::Arc;

/// A map of the nodes named `0` to `n - 1`.
fn map(n: u8) -> Shards {
    (0..n).fold(Shards::new(), |m, k| {
        m.with(Node::new(&[b'0' + k], None, &[9000]).unwrap())
            .unwrap()
    })
}

#[test]
fn a_map_is_seen_whole_with_its_count_and_never_goes_back() {
    // Built once, on the heap: a model thread's stack is small.
    let maps: Arc<[Shards]> = Arc::from(vec![map(1), map(2)]);
    let versions: Vec<u64> = maps.iter().map(Shards::version).collect();
    model(move || {
        let m = Arc::new(Membership::new());
        let publisher = {
            let (m, maps) = (Arc::clone(&m), Arc::clone(&maps));
            loom::thread::spawn(move || {
                assert!(m.publish(&maps[0]));
                assert!(m.publish(&maps[1]));
            })
        };
        let mut seen = 0;
        for _ in 0..3 {
            if let Some((count, shards)) = m.since(seen).map(|(c, s)| (c, s.version())) {
                assert!(count > seen, "a count goes forward");
                // The map published as the `count`th, whole.
                assert_eq!(
                    shards,
                    versions[count as usize - 1],
                    "whole, with its count"
                );
                seen = count;
            }
            loom::thread::yield_now();
        }
        publisher.join().unwrap();
        // Looking after the publisher ended sees its last map.
        let last = m.since(seen).map_or(seen, |(count, _)| count);
        assert_eq!(last, 2);
        assert_eq!(m.since(2).map(|(c, _)| c), None);
    });
}

#[test]
fn two_threads_that_look_each_see_the_last_map() {
    let three = Arc::new(map(3));
    model(move || {
        let m = Arc::new(Membership::new());
        let lookers: Vec<_> = (0..2)
            .map(|_| {
                let m = Arc::clone(&m);
                loom::thread::spawn(move || m.since(0).map(|(count, shards)| (count, shards.len())))
            })
            .collect();
        assert!(m.publish(&three));
        for looker in lookers {
            if let Some((count, len)) = looker.join().unwrap() {
                assert_eq!((count, len), (1, 3));
            }
        }
        assert_eq!(m.since(0).map(|(c, s)| (c, s.len())), Some((1, 3)));
    });
}
