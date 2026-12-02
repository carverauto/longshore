// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A cache, a key table and a mode table planned from settings that
//! override every default have what was set.

use super::read_tests::GIVEN;
use super::Settings;
use crate::keys::KeysConfig;
use crate::{CacheConfig, HEAD_MIN};
use longshore_common::io::Limits;

const MS: u64 = 1_000_000;
const TLS: bool = cfg!(feature = "tls-core");
/// Small buffers that hold an answer with 8 KiB of header lines.
const SMALL: u32 = 16 << 10;

/// Every setting of `GIVEN`, TLS only in a build with it.
fn given() -> Settings {
    let mut text = String::new();
    for (name, value, _) in GIVEN {
        if TLS || !name.contains("tls") {
            text.push_str(&format!("{name} = {value}\n"));
        }
    }
    let env: [(&str, &str); 0] = [];
    Settings::defaults()
        .with_file(text.as_bytes())
        .unwrap()
        .with_env(env)
        .unwrap()
}

#[test]
fn a_cache_planned_from_settings_has_them() {
    let settings = given();
    let base = settings.limits(Limits::BASE.with_small_buffer_size(SMALL));
    let (limits, config) = CacheConfig::plan(base, settings.sizes()).unwrap();
    assert_eq!(
        (config.conns(), config.tls(), config.origins()),
        (2048, TLS, 2)
    );
    assert_eq!(config.origin_requests(), 32);
    assert!(config.origin_client(&limits, 1).is_some());
    assert!(config.origin_client(&limits, 2).is_none());
    let s = config.sizes;
    assert_eq!(
        (s.window, s.head_ns, s.answer_ns, s.tick_ns),
        (8, 5_000 * MS, 120_000 * MS, MS)
    );
    assert_eq!(
        (s.uploads, s.parts, s.upload_ns),
        (8, 10_000, 3_600_000 * MS)
    );
    assert_eq!(s.origin_conns, 24);
    if TLS {
        assert_eq!(
            (limits.buffer_size(), config.tls_size),
            (128 << 10, 128 << 10)
        );
    }
}

#[test]
fn its_store_and_fills_have_them() {
    let settings = given();
    let base = settings.limits(Limits::BASE.with_small_buffer_size(SMALL));
    let (limits, config) = CacheConfig::plan(base, settings.sizes()).unwrap();
    let store = config.store();
    assert_eq!(
        (store.memory(), store.block(), store.disk(), store.drives()),
        (2048, 4 << 20, 8192, 4)
    );
    assert_eq!(
        (
            store.log(),
            store.log_most(),
            store.log_scan(),
            store.save()
        ),
        (true, 1 << 30, 1024, true)
    );
    assert_eq!(store.headers_max(), 8 << 10);
    let s = store.sizes;
    assert_eq!(
        (s.paths, s.key_max, s.seed, s.reads, s.writes),
        (100_000, 512, u64::MAX, 32, 12)
    );
    assert_eq!(limits.aligned_buffer_size(), 4 << 20);
    let fills = config.fills();
    assert_eq!(
        (fills.fills(), fills.requests(), fills.room, fills.waiters),
        (16, 20, 0, 512)
    );
    assert_eq!(
        (fills.attempts, fills.within_ns, fills.seed),
        (3, 1_500 * MS, 42)
    );
}

#[test]
fn the_key_and_mode_tables_have_them() {
    let settings = given();
    let base = settings.limits(Limits::BASE.with_small_buffer_size(SMALL));
    let (limits, _) = CacheConfig::plan(base, settings.sizes()).unwrap();
    let (_, keys) = KeysConfig::plan(limits, settings.keys_sizes()).unwrap();
    let k = keys.sizes();
    assert_eq!((k.keys, k.grants, k.id_max, k.secret_max), (8, 2, 20, 40));
    assert_eq!(
        (k.prefix_max, k.file_max, k.reread_ns),
        (0, 1 << 20, 30_000 * MS)
    );
    let read = if TLS { 128 << 10 } else { 1 << 20 };
    assert_eq!(keys.read_len(), read, "a file read into the class TLS took");
    let modes = settings.modes_sizes();
    assert_eq!((modes.rules(), modes.prefix_max()), (1000, 64));
}

#[test]
fn a_cache_planned_from_the_defaults_is_planned() {
    let settings = Settings::defaults();
    let base = settings.limits(Limits::BASE.with_small_buffer_size(HEAD_MIN));
    let (limits, config) = CacheConfig::plan(base, settings.sizes()).unwrap();
    assert_eq!(
        (config.conns(), config.store().memory(), config.origins()),
        (1024, 1024, 0)
    );
    assert!(KeysConfig::plan(limits, settings.keys_sizes()).is_ok());
    let headers = config.store().headers_max();
    assert!(
        headers < 4096,
        "auto: what the smallest answer buffer holds"
    );
}
