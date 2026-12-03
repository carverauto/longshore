// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a plan adds to `Limits`, what it says of the cache's share and of
//! its origins' clients, what it refuses, and what a cache built on it
//! refuses of its origins.

use crate::bench::{sizes, Bench, ACCEPT, ADDR, HEAD};
use longshore_common::io::{Limits, Op};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use longshore_s3_cache::fill::FillSizes;
use longshore_s3_cache::store::{StoreSizes, BLOCK_MIN};
use longshore_s3_cache::{
    Cache, CacheConfig, CacheSizes, ConfigError, Origin, HEAD_MIN, HEAD_MOST,
};
use std::net::SocketAddr;

fn base() -> Limits {
    Limits::BASE.with_small_buffer_size(HEAD)
}

#[test]
fn a_plan_adds_a_socket_two_buffers_and_an_operation_a_piece_a_connection() {
    let (limits, cfg) = CacheConfig::plan(base(), sizes(5)).unwrap();
    assert_eq!(limits.sockets_max(), 6, "five connections and the listener");
    assert_eq!(limits.small_buffers(), 10);
    assert_eq!(
        limits.ops_max(),
        5 * 5 + 3,
        "a window of four and one more a connection; an accept, a close and a timer"
    );
    assert_eq!((cfg.conns(), cfg.head_max()), (5, HEAD));
    assert_eq!((cfg.token_base(), cfg.tokens()), (0, 6 * 32));
    // The store's chunks: two of a block each.
    assert_eq!(
        (limits.aligned_buffers(), limits.aligned_buffer_size()),
        (2, BLOCK_MIN)
    );
    assert_eq!(cfg.store().memory(), 2);
}

#[test]
fn a_plan_goes_on_top_of_what_was_planned_before() {
    let before = base()
        .with_sockets_max(7)
        .with_small_buffers(3)
        .with_ops_max(20)
        .with_buffers(2)
        .with_buffer_size(4096);
    let sizes = sizes(2).with_token_base(1 << 40);
    let (limits, cfg) = CacheConfig::plan(before, sizes).unwrap();
    assert_eq!(limits.sockets_max(), 10);
    assert_eq!(limits.small_buffers(), 7);
    assert_eq!(limits.ops_max(), 20 + 2 * 5 + 3);
    assert_eq!((limits.buffers(), limits.buffer_size()), (2, 4096));
    assert_eq!((cfg.token_base(), cfg.tokens()), (1 << 40, 3 * 32));
    // The cache's sockets and buffers start where the others end.
    let mut b = Bench::over(before, sizes);
    assert_eq!(b.cache.listen(&mut b.io, ADDR).unwrap(), ADDR);
    let [Op::Accept { listener, sock }] = b.ops()[..] else {
        panic!("one accept");
    };
    assert_eq!((listener.get(), sock.get()), (7, 8));
    assert_eq!(b.io.submitted[0].0.get(), (1 << 40) + 2 * 32 + ACCEPT);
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
        CacheConfig::plan(limits, sizes(1)).map(|(_, cfg)| cfg.head_max())
    };
    assert_eq!(head_max(HEAD_MIN), Ok(HEAD_MIN));
    assert_eq!(head_max(HEAD_MIN - 1), Err(ConfigError::ClassSize));
    assert_eq!(head_max(HEAD_MOST), Ok(HEAD_MOST));
    assert_eq!(head_max(HEAD_MOST + 1), Ok(HEAD_MOST));
    assert_eq!((HEAD_MIN, HEAD_MOST), (1024, 65_535));
}

#[test]
fn a_plan_of_no_connection_no_tick_or_no_window_is_refused() {
    let plan = |sizes| CacheConfig::plan(base(), sizes).err();
    assert_eq!(plan(sizes(0)), Some(ConfigError::Zero));
    assert_eq!(plan(sizes(1).with_tick_ns(0)), Some(ConfigError::Zero));
    assert_eq!(plan(sizes(1).with_window(0)), Some(ConfigError::Window));
    assert_eq!(plan(sizes(1).with_window(17)), Some(ConfigError::Window));
    assert_eq!(plan(sizes(1).with_window(16)), None);
}

#[test]
fn a_plan_keeping_too_many_parts_or_for_no_time_is_refused() {
    let plan = |sizes| CacheConfig::plan(base(), sizes).err();
    let uploads = ConfigError::Uploads;
    assert_eq!(plan(sizes(1).with_uploads(1, 10_001)), Some(uploads));
    assert_eq!(plan(sizes(1).with_uploads(u32::MAX, 2)), Some(uploads));
    assert_eq!(plan(sizes(1).with_upload_ns(0)), Some(uploads));
    assert_eq!(plan(sizes(1).with_uploads(0, 0)), None, "none kept");
    assert_eq!(plan(sizes(1).with_uploads(2, 10_000)), None);
}

#[test]
fn what_the_store_refuses_the_plan_refuses() {
    let store = StoreSizes::new(2, 4).with_block(BLOCK_MIN + 1);
    let refused = CacheConfig::plan(base(), CacheSizes::new(1, store));
    assert_eq!(refused.unwrap_err(), ConfigError::Block);
    let other = base()
        .with_aligned_buffers(1)
        .with_aligned_buffer_size(4096);
    assert_eq!(
        CacheConfig::plan(other, sizes(1)).unwrap_err(),
        ConfigError::ClassSize
    );
}

#[test]
fn tokens_that_overflow_are_refused() {
    let plan = |conns, token_base| {
        let sizes = sizes(conns).with_token_base(token_base);
        CacheConfig::plan(base(), sizes).map(|(_, cfg)| cfg.tokens())
    };
    // Three connections and the listener take 128 tokens.
    assert_eq!(plan(3, u64::MAX - 128), Ok(128));
    assert_eq!(plan(3, u64::MAX - 127), Err(ConfigError::Tokens));
    assert_eq!(plan(u32::MAX, 0), Err(ConfigError::Tokens));
}

#[test]
fn counts_that_overflow_are_refused() {
    let plan = |limits: Limits, conns| CacheConfig::plan(limits, sizes(conns)).err();
    let most = u32::MAX;
    // Sockets: the connections and the listener.
    assert_eq!(plan(base().with_sockets_max(most - 3), 2), None);
    assert_eq!(
        plan(base().with_sockets_max(most - 2), 2),
        Some(ConfigError::Tokens)
    );
    // Operations: five a connection and three.
    assert_eq!(plan(base().with_ops_max(most - 13), 2), None);
    assert_eq!(
        plan(base().with_ops_max(most - 12), 2),
        Some(ConfigError::Tokens)
    );
    // Twice the connections.
    assert_eq!(plan(base(), most / 2 + 1), Some(ConfigError::Tokens));
    // Small buffers: two a connection, beside the store's two chunks,
    // and every buffer named by a u32.
    assert_eq!(plan(base().with_small_buffers(most - 6), 2), None);
    assert_eq!(
        plan(base().with_small_buffers(most - 5), 2),
        Some(ConfigError::ClassSize)
    );
    assert_eq!(
        plan(base().with_small_buffers(most - 6).with_buffers(1), 2),
        Some(ConfigError::ClassSize)
    );
}

#[test]
fn every_other_class_counts_toward_the_buffers_a_u32_names() {
    let plan = |limits: Limits| CacheConfig::plan(limits, sizes(1)).err();
    // Two small buffers and two chunks to come.
    let nearly = base().with_small_buffers(u32::MAX - 5);
    assert_eq!(plan(nearly), None);
    assert_eq!(plan(nearly.with_buffers(1)), None);
    assert_eq!(plan(nearly.with_buffers(2)), Some(ConfigError::ClassSize));
    assert_eq!(
        plan(nearly.with_ring_buffers(2)),
        Some(ConfigError::ClassSize)
    );
    assert_eq!(
        plan(nearly.with_area_pages(2)),
        Some(ConfigError::ClassSize)
    );
}

#[test]
fn origins_add_their_clients_sockets_heads_operations_and_tokens() {
    let fills = FillSizes::new(2, 8).with_races(1);
    let sized = sizes(2).with_fills(fills).with_origins(2, 3, 3);
    let (limits, cfg) = CacheConfig::plan(base(), sized).unwrap();
    assert_eq!(limits.sockets_max(), 3 + 2 * 3);
    assert_eq!(limits.small_buffers(), 4 + 2 * 3);
    assert_eq!(
        limits.ops_max(),
        13 + 2 * 3 * 3 + 2,
        "three a connection, one each"
    );
    assert_eq!(cfg.tokens(), 3 * 32 + 2 * 3 * 8);
    assert_eq!((cfg.origins(), cfg.origin_requests()), (2, 3));
    let second = cfg.origin_client(&limits, 1).unwrap().build().unwrap();
    assert_eq!(second.connections_max(), 3);
    assert_eq!(
        second.first_sock(),
        3 + 3,
        "behind the cache's and the first's"
    );
    assert_eq!(second.first_buf(), limits.small(4 + 3).get());
    assert_eq!(second.token_base(), 3 * 32 + 3 * 8);
    assert_eq!(second.buffer_size(), BLOCK_MIN, "a body of a block");
    assert_eq!(second.head_max(), HEAD, "as long as a small buffer");
    assert!(cfg.origin_client(&limits, 2).is_none());
    // Fewer operations than the fills may have at an origin, or no
    // connection, is refused.
    for refused in [
        sizes(2).with_fills(fills).with_origins(1, 3, 2),
        sizes(2).with_origins(1, 0, 100),
    ] {
        assert_eq!(
            CacheConfig::plan(base(), refused).unwrap_err(),
            ConfigError::Origins
        );
    }
}

/// The store of origin `n` of `cfg`, receiving bodies of `block` bytes.
fn s3(limits: &Limits, cfg: &CacheConfig, n: u16, block: u32) -> S3 {
    let mut client = cfg.origin_client(limits, n).unwrap().build().unwrap();
    if block != BLOCK_MIN {
        let b = longshore_http_client::client::ClientConfig::builder(
            client.connections_max(),
            client.first_sock(),
            client.first_buf(),
            block,
            client.token_base(),
        );
        client = b.head_max(HEAD).build().unwrap();
    }
    let credentials = Credentials::new("AKIDEXAMPLE", "secret").unwrap();
    let addr: SocketAddr = "192.0.2.80:80".parse().unwrap();
    let config = Config::new(
        Vendor::S3,
        "bucket.objects.test".into(),
        "us-test-1".into(),
        credentials,
        client,
        Endpoint::Fixed(addr),
    )
    .with_requests_max(cfg.origin_requests());
    S3::new(config)
}

#[test]
fn a_cache_refuses_origins_that_are_not_as_planned() {
    let sized = sizes(1)
        .with_fills(FillSizes::new(1, 4))
        .with_origins(2, 1, 1);
    let (limits, cfg) = CacheConfig::plan(base(), sized).unwrap();
    let build = |names: &[&str], blocks: [u32; 2]| {
        let origins = names
            .iter()
            .enumerate()
            .map(|(n, name)| Origin::new(name, s3(&limits, &cfg, n as u16, blocks[n])))
            .collect();
        Cache::new(cfg, &limits, origins).err()
    };
    let block = [BLOCK_MIN; 2];
    assert_eq!(build(&["one", "two"], block), None);
    assert_eq!(
        build(&["one"], block),
        Some(ConfigError::Origins),
        "too few"
    );
    assert_eq!(
        build(&["one", "one"], block),
        Some(ConfigError::Origins),
        "twice"
    );
    for name in ["no", "Upper", "under_score", &"x".repeat(64)] {
        assert_eq!(
            build(&["one", name], block),
            Some(ConfigError::Origins),
            "{name}"
        );
    }
    let half = [BLOCK_MIN, BLOCK_MIN / 2];
    assert_eq!(
        build(&["one", "two"], half),
        Some(ConfigError::Origins),
        "a body of half a block"
    );
}
