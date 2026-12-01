// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A map published once, and taken by each core that has not seen it.

use super::Membership;
use crate::shards::{Node, Shards};

fn map(names: &[&str]) -> Shards {
    names.iter().fold(Shards::new(), |m, n| {
        m.with(Node::new(n.as_bytes(), None, &[9000]).unwrap())
            .unwrap()
    })
}

#[test]
fn a_map_is_taken_once_by_whoever_has_not_seen_it() {
    let m = Membership::new();
    assert_eq!(m.since(0), None, "nothing published");
    assert!(m.publish(&map(&["a"])));
    let (seen, got) = m.since(0).unwrap();
    assert_eq!((seen, got), (1, map(&["a"])));
    assert_eq!(m.since(seen), None, "seen already");
    // The same map again is no change.
    assert!(!m.publish(&map(&["a"])));
    assert_eq!(m.published(), 1);
    assert!(m.publish(&map(&["a", "b"])));
    assert_eq!(m.since(seen), Some((2, map(&["a", "b"]))));
}
