// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a plan adds to `Limits`, what it says of the cache's share, and
//! what it refuses.

use crate::bench::{Bench, ACCEPT, ADDR, HEAD};
use longshore_cache::{CacheConfig, CacheSizes, ConfigError, HEAD_MIN, HEAD_MOST};
use longshore_common::io::{Limits, Op};

fn base() -> Limits {
    Limits::BASE.with_small_buffer_size(HEAD)
}

#[test]
fn a_plan_adds_a_socket_two_buffers_and_two_operations_a_connection() {
    let (limits, cfg) = CacheConfig::plan(base(), CacheSizes::new(5)).unwrap();
    assert_eq!(limits.sockets_max(), 6, "five connections and the listener");
    assert_eq!(limits.small_buffers(), 10);
    assert_eq!(
        limits.ops_max(),
        12,
        "two a connection and two for the listener"
    );
    assert_eq!((cfg.conns(), cfg.head_max()), (5, HEAD));
    assert_eq!((cfg.token_base(), cfg.tokens()), (0, 48));
}

#[test]
fn a_plan_goes_on_top_of_what_was_planned_before() {
    let before = base()
        .with_sockets_max(7)
        .with_small_buffers(3)
        .with_ops_max(20)
        .with_buffers(2)
        .with_buffer_size(4096);
    let sizes = CacheSizes::new(2).with_token_base(1 << 40);
    let (limits, cfg) = CacheConfig::plan(before, sizes).unwrap();
    assert_eq!(limits.sockets_max(), 10);
    assert_eq!(limits.small_buffers(), 7);
    assert_eq!(limits.ops_max(), 26);
    assert_eq!((limits.buffers(), limits.buffer_size()), (2, 4096));
    assert_eq!((cfg.token_base(), cfg.tokens()), (1 << 40, 24));
    // The cache's sockets and buffers start where the others end.
    let mut b = Bench::over(before, sizes);
    assert_eq!(b.cache.listen(&mut b.io, ADDR).unwrap(), ADDR);
    let [Op::Accept { listener, sock }] = b.ops()[..] else {
        panic!("one accept");
    };
    assert_eq!((listener.get(), sock.get()), (7, 8));
    assert_eq!(b.io.submitted[0].0.get(), (1 << 40) + 2 * 8 + ACCEPT);
    assert!(b.feed(2, ACCEPT, 0));
    let Op::Recv {
        buf,
        sock: accepted,
        ..
    } = b.ops()[0]
    else {
        panic!("a receive");
    };
    assert_eq!((buf, accepted.get()), (limits.small(3), 8));
}

#[test]
fn the_head_is_as_long_as_a_small_buffer_up_to_what_the_parser_holds() {
    let head_max = |size| {
        let limits = Limits::BASE.with_small_buffer_size(size);
        CacheConfig::plan(limits, CacheSizes::new(1)).map(|(_, cfg)| cfg.head_max())
    };
    assert_eq!(head_max(HEAD_MIN), Ok(HEAD_MIN));
    assert_eq!(head_max(HEAD_MIN - 1), Err(ConfigError::ClassSize));
    assert_eq!(head_max(HEAD_MOST), Ok(HEAD_MOST));
    assert_eq!(head_max(HEAD_MOST + 1), Ok(HEAD_MOST));
    assert_eq!((HEAD_MIN, HEAD_MOST), (1024, 65_535));
}

#[test]
fn a_plan_of_no_connection_is_refused() {
    assert_eq!(
        CacheConfig::plan(base(), CacheSizes::new(0)).unwrap_err(),
        ConfigError::Zero
    );
}

#[test]
fn tokens_that_overflow_are_refused() {
    let plan = |conns, token_base| {
        let sizes = CacheSizes::new(conns).with_token_base(token_base);
        CacheConfig::plan(base(), sizes).map(|(_, cfg)| cfg.tokens())
    };
    // Three connections and the listener take 32 tokens.
    assert_eq!(plan(3, u64::MAX - 32), Ok(32));
    assert_eq!(plan(3, u64::MAX - 31), Err(ConfigError::Tokens));
    assert_eq!(plan(u32::MAX, 0), Err(ConfigError::Tokens));
}

#[test]
fn counts_that_overflow_are_refused() {
    let plan = |limits: Limits, conns| CacheConfig::plan(limits, CacheSizes::new(conns)).err();
    let most = u32::MAX;
    // Sockets: the connections and the listener.
    assert_eq!(plan(base().with_sockets_max(most - 3), 2), None);
    assert_eq!(
        plan(base().with_sockets_max(most - 2), 2),
        Some(ConfigError::Tokens)
    );
    // Operations: two a connection and two.
    assert_eq!(plan(base().with_ops_max(most - 6), 2), None);
    assert_eq!(
        plan(base().with_ops_max(most - 5), 2),
        Some(ConfigError::Tokens)
    );
    // Twice the connections.
    assert_eq!(plan(base(), most / 2 + 1), Some(ConfigError::Tokens));
    // Small buffers: two a connection, and every buffer named by a u32.
    assert_eq!(plan(base().with_small_buffers(most - 4), 2), None);
    assert_eq!(
        plan(base().with_small_buffers(most - 3), 2),
        Some(ConfigError::ClassSize)
    );
    assert_eq!(
        plan(base().with_small_buffers(most - 4).with_buffers(1), 2),
        Some(ConfigError::ClassSize)
    );
}

#[test]
fn every_other_class_counts_toward_the_buffers_a_u32_names() {
    let plan = |limits: Limits| CacheConfig::plan(limits, CacheSizes::new(1)).err();
    let nearly = base().with_small_buffers(u32::MAX - 3);
    assert_eq!(plan(nearly), None);
    assert_eq!(plan(nearly.with_buffers(1)), None);
    assert_eq!(plan(nearly.with_buffers(2)), Some(ConfigError::ClassSize));
    assert_eq!(
        plan(nearly.with_aligned_buffers(2)),
        Some(ConfigError::ClassSize)
    );
    assert_eq!(
        plan(nearly.with_ring_buffers(2)),
        Some(ConfigError::ClassSize)
    );
    assert_eq!(
        plan(nearly.with_area_pages(2)),
        Some(ConfigError::ClassSize)
    );
}
