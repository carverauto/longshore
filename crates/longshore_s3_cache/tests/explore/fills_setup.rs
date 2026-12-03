// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! How the world of the exploration of fills is put together: the
//! backend's shares, the origin, the S3 store that asks it, and the
//! bytes of each version of the object.

use crate::fills_world::{BLOCK, CHUNKS, SIZE};
use longshore_common::io::{Limits, Sock};
use longshore_http_client::client::ClientConfig;
use longshore_http_client::server::{Server, ServerConfig};
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor, S3};
use longshore_s3_cache::store::{StoreConfig, StoreSizes};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

const CONNS: u32 = 2;
const HEAD: u32 = 2048;
pub const MS: u64 = 1_000_000;
/// How long the S3 store gives one request: past the half second after
/// which a fill is raced.
const TIMEOUT_NS: u64 = 800 * MS;
pub const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 80);
const S3_AT: u64 = 1 << 40;
const SERVER_AT: u64 = 2 << 40;
const STORE_AT: u64 = 3 << 40;

/// The bytes of version `seed` of the object.
pub fn object(seed: u8) -> Vec<u8> {
    (0..SIZE)
        .map(|at| (at as u8).wrapping_mul(13) ^ seed.wrapping_mul(0x5b))
        .collect()
}

/// The backend's share for the origin, the S3 store and its timer, and
/// the cache's store planned on it.
pub fn plan() -> (Limits, StoreConfig) {
    let base = Limits::BASE
        // The listener, the origin's connections, the S3 store's.
        .with_sockets_max(1 + 2 * CONNS)
        .with_buffers(2 * CONNS)
        .with_buffer_size(SIZE as u32)
        .with_small_buffers(CONNS)
        .with_small_buffer_size(HEAD)
        .with_ops_max(4 * CONNS + 2);
    let sizes = StoreSizes::new(CHUNKS, 2)
        .with_block(BLOCK)
        .with_key_max(8)
        .with_token_base(STORE_AT);
    StoreConfig::plan(base, sizes).expect("the plan")
}

pub fn origin() -> Server {
    let config = ServerConfig::builder(Sock::new(0), CONNS, 1, 0, SIZE as u32, SERVER_AT)
        .head_max(HEAD)
        .objects_max(2)
        .checksum(|bytes: &[u8]| {
            longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(bytes))
        })
        .build()
        .expect("the origin's configuration");
    Server::new(config)
}

/// The S3 store: a body of a block at most, as the fills require.
pub fn client(limits: &Limits, requests: u32) -> S3 {
    let http = ClientConfig::builder(CONNS, 1 + CONNS, limits.buffers(), BLOCK, S3_AT)
        .head_max(HEAD)
        .max_age_ns(60_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(TIMEOUT_NS)
        .zero_copy_min(4096)
        .build()
        .expect("the client's configuration");
    let credentials = Credentials::new("AKIDEXAMPLE", "secret").expect("credentials");
    let (host, region) = ("bucket.objects.test".into(), "us-test-1".into());
    let config = Config::new(
        Vendor::S3,
        host,
        region,
        credentials,
        http,
        Endpoint::Fixed(ADDR),
    )
    .with_requests_max(requests)
    .with_attempts_max(1)
    .with_backoff_ns(50 * MS)
    .with_backoff_max_ns(100 * MS)
    .with_require_checksums(true);
    S3::new(config)
}
