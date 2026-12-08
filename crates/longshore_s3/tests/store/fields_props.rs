// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property tests (Hegel) for the `Content-Range` reader and a cluster's
//! shard map: what each writes, or a store writes, is read back as it
//! was, and nothing else is.

use hegel::generators as gs;
use hegel::TestCase;
use longshore_s3::report::ContentRange;
use longshore_s3::shards::{Node, Shards, CORES_MOST, NAME_MOST, TEXT_MOST};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

fn number(tc: &TestCase) -> u64 {
    if tc.draw(gs::booleans()) {
        tc.draw(gs::integers::<u64>())
    } else {
        tc.draw(gs::integers::<u64>().max_value(1000))
    }
}

/// A range is read exactly when it keeps `first <= last < size`, and
/// one read is read again the same from a form with other digits.
#[hegel::test]
fn a_content_range_is_read_only_when_it_is_one(tc: TestCase) {
    let (first, last) = (number(&tc), number(&tc));
    let size = tc.draw(gs::booleans()).then(|| number(&tc));
    let told = match size {
        Some(n) => format!("bytes {first}-{last}/{n}"),
        None => format!("bytes {first}-{last}/*"),
    };
    let read = ContentRange::parse(told.as_bytes());
    let valid = first <= last && size.is_none_or(|n| last < n);
    assert_eq!(read.is_some(), valid, "{told}");
    // Leading zeros are digits too; a sign, a space or a hex digit is not.
    let padded = told.replacen("bytes ", "bytes 00", 1);
    assert_eq!(ContentRange::parse(padded.as_bytes()), read, "{padded}");
    let at = tc.draw(gs::integers::<usize>().min_value(6).max_value(told.len()));
    let wrong = tc.draw(gs::sampled_from(vec!['+', ' ', 'a', '-', '/']));
    let mut spoiled = told.clone();
    spoiled.insert(at, wrong);
    if let Some(r) = ContentRange::parse(spoiled.as_bytes()) {
        // Only a `-` or `/` put where one already stands can read as a
        // range, and then not as this one.
        assert!(matches!(wrong, '-' | '/') && Some(r) != read, "{spoiled}");
    }
}

fn name(tc: &TestCase) -> Vec<u8> {
    let len = tc.draw(gs::integers::<usize>().min_value(1).max_value(NAME_MOST));
    (0..len)
        .map(|_| tc.draw(gs::integers::<u8>().min_value(b'!').max_value(b'~')))
        .collect()
}

fn addr(tc: &TestCase) -> Option<IpAddr> {
    match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => None,
        1 => Some(IpAddr::V4(Ipv4Addr::from(tc.draw(gs::integers::<u32>())))),
        _ => Some(IpAddr::V6(Ipv6Addr::from(tc.draw(gs::integers::<u128>())))),
    }
}

#[cfg(test)]
fn node(tc: &TestCase) -> Node {
    let cores = tc.draw(gs::integers::<usize>().min_value(1).max_value(CORES_MOST));
    let ports: Vec<u16> = (0..cores).map(|_| tc.draw(gs::integers::<u16>())).collect();
    Node::new(&name(tc), addr(tc), &ports)
        .expect("a visible name and some ports make a node")
        .leaving(tc.draw(gs::booleans()))
}

/// A map written as text is read back as the same map, of the same
/// version, within `TEXT_MOST`; written for its own nodes, it is read
/// back with each node at the address the reader gives.
#[hegel::test]
fn a_shard_map_written_is_read_back(tc: TestCase) {
    let mut map = Shards::new();
    for _ in 0..tc.draw(gs::integers::<usize>().max_value(12)) {
        map = map.with(node(&tc)).expect("the map has room");
    }
    let mut text = vec![0u8; TEXT_MOST];
    let len = map.write(&mut text, false).expect("a map fits TEXT_MOST");
    let read = Shards::read(&text[..len], None).expect("a map written is read");
    assert_eq!(read, map);
    assert_eq!(read.version(), map.version());
    let here = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let own_len = map.write(&mut text, true).expect("a map fits TEXT_MOST");
    let own = Shards::read(&text[..own_len], Some(here)).expect("a map written is read");
    assert!(own.nodes().all(|n| n.addr() == Some(here)));
    let names = |m: &Shards| m.nodes().map(|n| n.name().to_vec()).collect::<Vec<_>>();
    assert_eq!(names(&own), names(&map));
    // One byte short, it is not written at all.
    assert_eq!(map.write(&mut text[..own_len - 1], true), None);
}

/// The version of a map is that of its nodes, whatever their order.
#[hegel::test]
fn a_shard_maps_version_is_of_its_nodes_not_their_order(tc: TestCase) {
    let nodes: Vec<Node> = (0..tc.draw(gs::integers::<usize>().min_value(1).max_value(8)))
        .map(|_| node(&tc))
        .collect();
    let forward = nodes.iter().fold(Shards::new(), |m, n| m.with(*n).unwrap());
    let backward = nodes
        .iter()
        .rev()
        .fold(Shards::new(), |m, n| m.with(*n).unwrap());
    // A name given twice keeps its last node, which order changes.
    let mut seen: Vec<&[u8]> = nodes.iter().map(Node::name).collect();
    seen.sort_unstable();
    seen.dedup();
    if seen.len() == nodes.len() {
        assert_eq!(forward.version(), backward.version());
    }
}
