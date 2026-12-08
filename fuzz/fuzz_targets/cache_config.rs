// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! The files a cache's operator writes, any bytes, read as the cache
//! reads them: a settings file, a key file and a mode file. Never a
//! panic, and every refusal is typed. Settings read are written back by
//! `describe` as a file that reads back to the same values, and settings
//! that pass their check plan without a panic. A key file refused leaves
//! the table as it was; one taken passes the table's audit. A mode file
//! refused leaves no rule; one taken holds no more rules than the table
//! does.

use libfuzzer_sys::fuzz_target;
use longshore_common::io::{FileId, Limits};
use longshore_s3_cache::keys::{Keys, KeysConfig, KeysSizes};
use longshore_s3_cache::modes::{Modes, ModesSizes};
use longshore_s3_cache::settings::Settings;

/// A key file the table holds before the fuzzer's is read.
const GOOD: &[u8] = b"AKIAGOOD wJalrXUtnFEMI/K7MDENG 0:r: 1:rw:logs/\n";

fn settings(data: &[u8]) {
    let Ok(read) = Settings::defaults().with_file(data) else {
        return;
    };
    let written = read.describe().to_string();
    let again = Settings::defaults()
        .with_file(written.as_bytes())
        .expect("a described file reads back");
    for s in Settings::table() {
        let name = s.name();
        assert_eq!(again.value(name), read.value(name), "{name}");
        assert_eq!(again.is_auto(name), read.is_auto(name), "{name}");
    }
    if read.check().is_ok() {
        let _ = read.sizes();
        let _ = read.store_sizes();
        let _ = read.fill_sizes();
        let _ = read.keys_sizes();
        let _ = read.modes_sizes();
        let _ = read.limits(Limits::BASE);
    }
}

fn keys(data: &[u8]) {
    let sizes = KeysSizes::new(4, 8).with_file_max(4096);
    let (limits, config) = KeysConfig::plan(Limits::BASE, sizes).expect("a small table plans");
    let mut keys = Keys::new(config, &limits, "us-east-1", FileId::new(0));
    keys.load(GOOD).expect("the good file loads");
    match keys.load(data) {
        Ok(()) => {
            assert!(keys.len() <= 4);
            assert!(keys.audit().is_ok());
        }
        Err(_) => {
            assert_eq!(keys.len(), 1, "a refused file changed the table");
            assert!(keys.audit().is_ok());
        }
    }
}

fn modes(data: &[u8]) {
    let mut modes = Modes::new(ModesSizes::new(4).with_prefix_max(16));
    match modes.load(data) {
        Ok(()) => assert!(modes.len() <= 4),
        Err(e) => {
            assert!(e.line() >= 1);
            assert!(modes.is_empty(), "a refused file left rules");
        }
    }
    for key in [&b""[..], b"a", b"logs/x", data] {
        let _ = modes.mode(0, key);
    }
}

fuzz_target!(|data: &[u8]| {
    settings(data);
    keys(data);
    modes(data);
});
