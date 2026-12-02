// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Settings left at their defaults give what the builders give: a
//! builder's default changed without the table fails here.

use super::table::TABLE;
use super::Settings;
use crate::keys::KeysSizes;
use crate::modes::ModesSizes;
use crate::store::{StoreSizes, HEADERS_DEFAULT};
use crate::{CacheConfig, CacheSizes, HEAD_MIN, TLS_BUFFER_DEFAULT};
use longshore_common::io::Limits;
use longshore_http_client::client::ClientConfig;
use longshore_s3::creds::Credentials;
use longshore_s3::s3::{Config, Endpoint, Vendor};

/// The defaults of the settings whose builders take them as arguments.
const CONNS: u32 = 1024;
const MEMORY: u32 = 1024;
const PATHS: u32 = 16_384;

fn base() -> Limits {
    Limits::BASE.with_small_buffer_size(HEAD_MIN)
}

fn with(text: &str) -> Settings {
    Settings::defaults().with_file(text.as_bytes()).unwrap()
}

#[test]
fn the_cache_counts_are_the_builders_and_the_fills_the_plans_own() {
    let builder = CacheSizes::new(CONNS, StoreSizes::new(MEMORY, PATHS));
    let mut given = Settings::defaults().sizes();
    let (_, by_settings) = CacheConfig::plan(base(), given).unwrap();
    let (_, by_builder) = CacheConfig::plan(base(), builder).unwrap();
    assert_eq!(
        by_settings.fills(),
        by_builder.fills(),
        "the plan's own fills"
    );
    assert!(given.fills.is_some());
    given.fills = None;
    assert_eq!(given, builder);
}

#[test]
fn the_store_counts_are_the_builders_with_a_disk_tier_a_log_and_a_save() {
    let given = with("store.disk_chunks = 2048\nstore.log = true\nstore.save = true\n");
    let mut store = given.store_sizes();
    let builder = StoreSizes::new(MEMORY, PATHS)
        .with_disk(2048, 1)
        .with_log()
        .with_save();
    let limits = base().with_block_size(4096);
    let (_, by_settings) = crate::store::StoreConfig::plan(limits, store).unwrap();
    let (_, by_builder) = crate::store::StoreConfig::plan(limits, builder).unwrap();
    assert_eq!(by_settings.log_scan(), by_builder.log_scan());
    assert_eq!(by_settings.log_most(), by_builder.log_most());
    assert_eq!(store.log_most, None, "auto: the store's own");
    store.log_scan = None;
    assert_eq!(store, builder);
    assert_eq!(by_settings.headers_max(), HEADERS_DEFAULT);
}

#[test]
fn the_key_and_mode_tables_are_the_builders() {
    let given = Settings::defaults();
    assert_eq!(given.keys_sizes(), KeysSizes::new(64, 16));
    assert_eq!(given.modes_sizes(), ModesSizes::new(64));
}

#[test]
fn the_origins_take_what_an_s3_store_takes_unless_set() {
    let given = with("origins.count = 2\n");
    let sizes = given.sizes();
    assert_eq!((sizes.origins, sizes.origin_requests), (2, 64));
    assert_eq!(sizes.origin_conns, 64, "auto: a connection a request");
    let http = ClientConfig::builder(1, 0, 0, 64 << 10, 0).build().unwrap();
    let credentials = Credentials::new("AKIDEXAMPLE", "secret").unwrap();
    let addr = "127.0.0.1:80".parse().unwrap();
    let (host, region) = (String::from("bucket.test"), String::from("us-test-1"));
    let s3 = Config::new(
        Vendor::S3,
        host,
        region,
        credentials,
        http,
        Endpoint::Fixed(addr),
    );
    assert_eq!(s3.requests_max(), sizes.origin_requests);
}

#[test]
fn tls_takes_the_buffers_the_plan_takes_unless_set() {
    let given = with("serve.tls = true\n");
    let limits = given.limits(base());
    assert_eq!(limits.buffer_size(), TLS_BUFFER_DEFAULT);
    if cfg!(feature = "tls-core") {
        let (_, by_settings) = CacheConfig::plan(limits, given.sizes()).unwrap();
        let builder = CacheSizes::new(CONNS, StoreSizes::new(MEMORY, PATHS)).with_tls();
        let (_, by_builder) = CacheConfig::plan(base(), builder).unwrap();
        assert_eq!(by_settings.tls_size, by_builder.tls_size);
    }
}

#[test]
fn every_default_is_within_its_range_and_every_name_and_variable_its_own() {
    for (i, s) in TABLE.iter().enumerate() {
        if let Some(value) = s.default() {
            assert!(s.allows(value), "{}", s.name());
        }
        for other in &TABLE[i + 1..] {
            assert_ne!(s.name(), other.name());
            assert_ne!(s.env(), other.env());
        }
    }
    assert_eq!(Settings::default(), Settings::defaults());
}
