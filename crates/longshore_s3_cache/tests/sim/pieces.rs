// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Bodies of several blocks: their pieces found in memory, read from
//! disk and fetched at once, and sent in order; many clients of one cold
//! block; a client that leaves while its request waits; and the same
//! reads on a network that cuts sends and receives short.

use crate::front::{body, get, split, Front, Plan, BLOCK};
use crate::peer::End;
use longshore_common::sim::Faults;

/// Client `i` sends `request` and reads `expect` bytes; the body.
fn read(f: &mut Front, i: usize, request: &[u8], expect: usize) -> Vec<u8> {
    f.start(i, request, expect);
    f.run(20_000);
    assert_eq!(f.peers[i].end, Some(End::Whole), "{:?}", f.peers[i]);
    let got = f.received(i);
    split(&got).1.to_vec()
}

/// The head of a 200 of `len` bytes at `etag`.
fn ok_head(len: usize, etag: &str) -> usize {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n"
    )
    .len()
}

/// The head of a 206 of `first..=last` of `size` bytes at `etag`.
fn part_head((first, last, size): (usize, usize, usize), etag: &str) -> usize {
    let len = last - first + 1;
    format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\n\
         Content-Range: bytes {first}-{last}/{size}\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n"
    )
    .len()
}

/// Every key the tests here put.
const KEYS: [&str; 8] = [
    "obj", "big", "three", "hot", "slow", "cut", "missing", "small",
];

#[test]
fn an_object_of_four_blocks_goes_out_whole_and_in_order_through_a_window_of_two() {
    let mut plan = Plan::new(2, 8);
    plan.window = 2;
    let mut f = Front::new(plan);
    let len = 4 * BLOCK as usize - 17;
    let bytes = body(3, len);
    let etag = f.put("big", &bytes);
    assert_eq!(
        read(&mut f, 0, &get("big", ""), ok_head(len, &etag) + len),
        bytes
    );
    assert_eq!(f.cache.counts().misses(), 4);
    // And again from memory, a range across three of them.
    let (first, last) = (BLOCK as usize - 5, 3 * BLOCK as usize + 5);
    let range = format!("Range: bytes={first}-{last}\r\n");
    let expect = part_head((first, last, len), &etag) + last - first + 1;
    assert_eq!(
        read(&mut f, 1, &get("big", &range), expect),
        &bytes[first..=last]
    );
    assert_eq!(
        f.cache.counts().memory_hits(),
        4,
        "four pieces of four blocks"
    );
    assert!(f.let_go(&KEYS));
}

#[test]
fn a_body_of_blocks_in_memory_on_disk_and_uncached_goes_out_in_order() {
    let mut plan = Plan::new(4, 2);
    plan.store = plan.store.with_disk(8, 1);
    let mut f = Front::new(plan);
    f.disk_ready();
    let len = 3 * BLOCK as usize;
    let bytes = body(5, len);
    let etag = f.put("three", &bytes);
    let range = |n: usize| {
        format!(
            "Range: bytes={}-{}\r\n",
            n * BLOCK as usize,
            n * BLOCK as usize + 9
        )
    };
    let ten = |n: usize| part_head((n * BLOCK as usize, n * BLOCK as usize + 9, len), &etag) + 10;
    // Block 0 fetched and read again; block 1 fetched, which sends block
    // 0, read since it came, to disk.
    let _: Vec<u8> = read(&mut f, 0, &get("three", &range(0)), ten(0));
    let _: Vec<u8> = read(&mut f, 1, &get("three", &range(0)), ten(0));
    let _: Vec<u8> = read(&mut f, 2, &get("three", &range(1)), ten(1));
    f.steps(50);
    let store = f.cache.store();
    assert_eq!((store.memory_blocks(), store.disk_blocks()), (1, 1));
    let before = f.cache.counts();
    let whole = read(&mut f, 3, &get("three", ""), ok_head(len, &etag) + len);
    assert_eq!(whole, bytes, "every byte, in order");
    let after = f.cache.counts();
    assert_eq!(after.memory_hits() - before.memory_hits(), 1, "block 1");
    assert_eq!(after.disk_hits() - before.disk_hits(), 1, "block 0");
    assert_eq!(after.misses() - before.misses(), 1, "block 2");
}

#[test]
fn a_hundred_clients_of_one_cold_block_cost_the_origin_one_head_and_one_get() {
    let mut plan = Plan::new(100, 4);
    plan.fills = plan.fills.with_room(0);
    plan.fills = longshore_s3_cache::fill::FillSizes::new(4, 128);
    let mut f = Front::new(plan);
    let bytes = body(9, 5000);
    let etag = f.put("hot", &bytes);
    let expect = ok_head(5000, &etag) + 5000;
    for i in 0..100 {
        f.start(i, &get("hot", ""), expect);
    }
    f.run(20_000);
    for i in 0..100 {
        assert_eq!(f.peers[i].end, Some(End::Whole), "client {i}");
        assert_eq!(split(&f.received(i)).1, bytes, "client {i}");
    }
    assert_eq!(f.server.requests(), 2, "one HEAD, one GET");
    let counts = f.cache.counts();
    assert_eq!(counts.reads(), 100);
    assert!(counts.misses() >= 1 && counts.misses() + counts.memory_hits() == 100);
    assert!(f.let_go(&KEYS));
}

#[test]
fn a_client_that_leaves_while_its_block_is_fetched_holds_nothing() {
    let mut f = Front::new(Plan::new(2, 4));
    let bytes = body(1, 3000);
    let etag = f.put("slow", &bytes);
    // The origin answers the HEAD, and holds the GET back.
    f.server
        .script(longshore_http_client::server::Behavior::Normal);
    f.server
        .script(longshore_http_client::server::Behavior::Stall);
    let expect = ok_head(3000, &etag) + 3000;
    // A client that closes once its request is sent: it expects nothing.
    f.start(0, &get("slow", ""), 0);
    f.steps(50);
    assert_eq!(f.peers[0].end, Some(End::Whole));
    assert_eq!(
        f.cache.fills().waiting(),
        1,
        "its request waits for the fetch"
    );
    // Another client wants the same, and waits for the same fetch, which
    // the origin's store gives up after a second and sends again.
    let got = read(&mut f, 1, &get("slow", ""), expect);
    assert_eq!(got, bytes);
    // The first is told nothing: its head found the connection gone.
    f.steps(50);
    assert_eq!(f.cache.fills().waiting(), 0, "nobody waits");
    assert_eq!(f.cache.open(), 0, "both are closed");
    assert_eq!(f.cache.counts().cut(), 1);
    assert_eq!(f.cache.counts().reads(), 1);
    assert_eq!(f.server.requests(), 3, "a HEAD, the GET given up, the GET");
    assert!(f.let_go(&KEYS));
}

#[test]
fn reads_on_a_network_that_cuts_sends_and_receives_short_lose_no_byte() {
    for seed in 0..12 {
        let mut plan = Plan::new(3, 8);
        plan.seed = seed;
        plan.window = 2;
        plan.faults = Faults::NONE
            .with_short_send(200_000)
            .with_partial_recv(200_000)
            .with_delay(100_000);
        let mut f = Front::new(plan);
        let len = 2 * BLOCK as usize + 1234;
        let bytes = body(seed as u8, len);
        let etag = f.put("cut", &bytes);
        let expect = ok_head(len, &etag) + len;
        for i in 0..3 {
            f.start(i, &get("cut", ""), expect);
        }
        f.run(50_000);
        for i in 0..3 {
            assert_eq!(f.peers[i].end, Some(End::Whole), "seed {seed} client {i}");
            assert_eq!(split(&f.received(i)).1, bytes, "seed {seed} client {i}");
        }
        assert!(f.let_go(&KEYS), "seed {seed}");
    }
}
