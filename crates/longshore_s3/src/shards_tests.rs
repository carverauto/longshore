// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Who owns a key, and how little moves when nodes come and go.

use super::{Node, Owner, Shards, TEXT_MOST};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

fn node(name: &str, cores: u16) -> Node {
    let ports: Vec<u16> = (0..cores).map(|c| 9000 + c).collect();
    Node::new(name.as_bytes(), None, &ports).unwrap()
}

fn map(nodes: &[(&str, u16)]) -> Shards {
    nodes
        .iter()
        .fold(Shards::new(), |m, (n, c)| m.with(node(n, *c)).unwrap())
}

/// The owner of each of `n` keys, by node name and core.
fn owners(m: &Shards, n: u32) -> Vec<(Vec<u8>, u16)> {
    (0..n)
        .map(|k| {
            let o = m.owner(b"bucket", format!("data/{k}").as_bytes()).unwrap();
            (m.node(o.node).unwrap().name().to_vec(), o.core)
        })
        .collect()
}

#[test]
fn the_owner_is_the_same_whatever_the_order_and_never_changes() {
    let one = map(&[("cache-0", 4), ("cache-1", 4), ("cache-2", 4)]);
    let two = map(&[("cache-2", 4), ("cache-0", 4), ("cache-1", 4)]);
    assert_eq!(owners(&one, 1000), owners(&two, 1000));
    assert_eq!(one.version(), two.version());
    // Fixed: every node and client, of any build, names these.
    let named = |key: &str| {
        let o = one.owner(b"bucket", key.as_bytes()).unwrap();
        (one.node(o.node).unwrap().name().to_vec(), o.core)
    };
    for (key, (name, core)) in ["a", "data/7", "x/y/z.parquet"].iter().zip(GOLDEN) {
        assert_eq!(named(key), (name.as_bytes().to_vec(), core), "{key}");
    }
}

/// The owners `the_owner_is_the_same_whatever_the_order_and_never_changes`
/// fixes.
const GOLDEN: [(&str, u16); 3] = [("cache-0", 1), ("cache-1", 2), ("cache-2", 1)];

#[test]
fn a_node_leaving_moves_only_what_it_owned() {
    let before = map(&[("a", 4), ("b", 4), ("c", 4), ("d", 4)]);
    let after = map(&[("a", 4), ("b", 4), ("d", 4)]);
    for (was, now) in owners(&before, 20_000).iter().zip(owners(&after, 20_000)) {
        if was.0 != b"c" {
            assert_eq!(*was, now, "a key not of `c` moved");
        }
    }
    // Leaving is the same as gone, for ownership.
    let leaving = before.with(node("c", 4).leaving(true)).unwrap();
    assert_eq!(owners(&leaving, 20_000), owners(&after, 20_000));
}

#[test]
fn a_node_added_takes_its_share_and_nothing_else_moves() {
    let before = map(&[("a", 4), ("b", 4), ("c", 4)]);
    let after = before.with(node("d", 4)).unwrap();
    let (old, new) = (owners(&before, 20_000), owners(&after, 20_000));
    let moved = old.iter().zip(&new).filter(|(o, n)| o != n);
    let mut count = 0;
    for (_, n) in moved {
        assert_eq!(n.0, b"d", "a key moved to a node that was there");
        count += 1;
    }
    // A quarter, give or take.
    assert!((4_000..6_000).contains(&count), "{count} of 20000 moved");
}

#[test]
fn keys_spread_evenly_over_nodes_and_cores() {
    let m = map(&[("a", 8), ("b", 8), ("c", 8), ("d", 8)]);
    let all = owners(&m, 64_000);
    for name in [b"a", b"b", b"c", b"d"] {
        let of = all.iter().filter(|(n, _)| n == name).count();
        assert!((15_000..17_000).contains(&of), "{of} for a node");
        for core in 0..8 {
            let at = all.iter().filter(|(n, c)| n == name && *c == core).count();
            assert!((1_700..2_300).contains(&at), "{at} for a core");
        }
    }
}

#[test]
fn a_map_of_nobody_but_those_leaving_owns_nothing() {
    assert_eq!(Shards::new().owner(b"b", b"k"), None);
    let gone = map(&[("a", 2)]).with(node("a", 2).leaving(true)).unwrap();
    assert_eq!(gone.owner(b"b", b"k"), None);
    let one = map(&[("a", 2)]);
    assert!(matches!(one.owner(b"b", b"k"), Some(Owner { node: 0, .. })));
}

#[test]
fn a_map_told_as_text_reads_back_alike() {
    let v4 = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 7));
    let v6 = IpAddr::V6(Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 9));
    let m = Shards::new()
        .with(node("cache-0", 3).at(v4))
        .and_then(|m| m.with(node("cache-1", 1).at(v6).leaving(true)))
        .unwrap();
    let mut text = [0u8; TEXT_MOST];
    let len = m.write(&mut text, false).unwrap();
    let said = String::from_utf8(text[..len].to_vec()).unwrap();
    assert!(
        said.contains("node cache-0 10.0.0.7 0 9000,9001,9002\n"),
        "{said}"
    );
    assert!(said.contains("node cache-1 fd00::9 1 9000\n"), "{said}");
    assert_eq!(Shards::read(&text[..len], None), Some(m));
    // Its own shards, its address left to the asker.
    let own = m.write(&mut text, true).unwrap();
    let asked = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 8));
    let read = Shards::read(&text[..own], Some(asked)).unwrap();
    assert!(read.nodes().all(|n| n.addr() == Some(asked)));
    assert_eq!(m.write(&mut text[..10], false), None, "too short");
}

#[test]
fn what_is_not_a_map_is_none() {
    for bad in [
        &b""[..],
        b"shards 2 1\n",
        b"shards 1 x\n",
        b"shards 1 1\nnode a - 0\n",
        b"shards 1 1\nnode a - 2 9000\n",
        b"shards 1 1\nnode a - 0 9000 extra\n",
        b"shards 1 1\nnode a nowhere 0 9000\n",
        b"shards 1 1\nnodes a - 0 9000\n",
    ] {
        assert_eq!(
            Shards::read(bad, None),
            None,
            "{:?}",
            String::from_utf8_lossy(bad)
        );
    }
    assert_eq!(Node::new(b"", None, &[1]), None);
    assert_eq!(Node::new(b"has space", None, &[1]), None);
    assert_eq!(Node::new(b"a", None, &[]), None);
}

#[test]
fn the_version_changes_with_any_change() {
    let m = map(&[("a", 2), ("b", 2)]);
    let versions = [
        m.version(),
        m.with(node("a", 3)).unwrap().version(),
        m.with(node("a", 2).leaving(true)).unwrap().version(),
        m.with(node("c", 2)).unwrap().version(),
        m.with(node("a", 2).at(IpAddr::V4(Ipv4Addr::LOCALHOST)))
            .unwrap()
            .version(),
    ];
    for (k, v) in versions.iter().enumerate() {
        assert!(!versions[..k].contains(v), "version {k} repeats");
    }
}
