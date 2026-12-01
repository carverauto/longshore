// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Every setting read from a file and from the environment, in each
//! unit's forms, and the environment over the file.

use super::table::TABLE;
use super::{Settings, Source};

const MS: u64 = 1_000_000;
const S: u64 = 1_000 * MS;

/// A value other than its default for every setting, as written, and as
/// read. Together they agree with each other.
pub(super) const GIVEN: [(&str, &str, u64); 44] = [
    ("serve.connections", "2048", 2048),
    ("serve.window", "8", 8),
    ("serve.stream_chunks", "6", 6),
    ("serve.head_timeout", "5s", 5 * S),
    ("serve.answer_timeout", "2m", 120 * S),
    ("serve.tick", "1ms", MS),
    ("serve.tls", "true", 1),
    ("tls.buffer", "128KiB", 128 << 10),
    ("store.memory_chunks", "2048", 2048),
    ("store.paths", "100000", 100_000),
    ("store.key_max", "512", 512),
    ("store.headers_max", "8 KiB", 8 << 10),
    ("store.block", "4MiB", 4 << 20),
    ("store.disk_chunks", "8192", 8192),
    ("store.drives", "4", 4),
    ("store.disk_reads", "32", 32),
    ("store.disk_writes", "12", 12),
    ("store.log", "true", 1),
    ("store.log_most", "1GiB", 1 << 30),
    ("store.log_scan", "1024", 1024),
    ("store.save", "true", 1),
    ("store.seed", "18446744073709551615", u64::MAX),
    ("fills.in_flight", "16", 16),
    ("fills.room", "0", 0),
    ("fills.races", "4", 4),
    ("fills.waiters", "512", 512),
    ("fills.attempts", "3", 3),
    ("fills.timeout", "1500ms", 1_500 * MS),
    ("fills.seed", "42", 42),
    ("origins.count", "2", 2),
    ("origins.connections", "24", 24),
    ("origins.requests", "32", 32),
    ("uploads.count", "8", 8),
    ("uploads.parts", "10000", 10_000),
    ("uploads.timeout", "1h", 3_600 * S),
    ("keys.count", "8", 8),
    ("keys.grants", "2", 2),
    ("keys.id_max", "20", 20),
    ("keys.secret_max", "40", 40),
    ("keys.prefix_max", "0", 0),
    ("keys.file_max", "1MiB", 1 << 20),
    ("keys.reread", "30s", 30 * S),
    ("modes.rules", "1000", 1000),
    ("modes.prefix_max", "64", 64),
];

/// What the settings that others need are set to before each is given
/// on its own.
const NEEDED: &str =
    "serve.tls = true\nstore.disk_chunks = 8192\nstore.log = true\norigins.count = 1\n";

/// `GIVEN` as a settings file, a comment and a blank line between lines.
pub(super) fn file() -> String {
    let mut text = String::from("# every setting\n");
    for (name, value, _) in GIVEN {
        text.push_str(&format!("{name} = {value}   # set\n\n"));
    }
    text
}

#[test]
fn every_setting_is_given_once() {
    assert_eq!(GIVEN.len(), TABLE.len());
    for (s, (name, _, value)) in TABLE.iter().zip(GIVEN) {
        assert_eq!(s.name(), name);
        assert_ne!(s.default(), Some(value), "{name}: not its default");
    }
}

#[test]
fn every_setting_reads_from_a_file_with_its_line() {
    let read = Settings::defaults().with_file(file().as_bytes()).unwrap();
    for (n, (name, _, value)) in GIVEN.iter().enumerate() {
        assert_eq!(read.value(name), Some(*value), "{name}");
        let line = u32::try_from(2 + 2 * n).unwrap();
        assert_eq!(read.source(name), Some(Source::File { line }), "{name}");
        assert_eq!(read.is_auto(name), Some(false));
    }
    assert_eq!(read.check(), Ok(()), "the values agree");
    let env: [(&str, &str); 0] = [];
    assert_eq!(read.clone().with_env(env), Ok(read));
}

#[test]
fn every_setting_reads_from_its_variable_over_the_file() {
    let needed = Settings::defaults().with_file(NEEDED.as_bytes()).unwrap();
    for s in &TABLE {
        let (_, text, value) = GIVEN.iter().find(|(name, ..)| *name == s.name()).unwrap();
        let env = [
            (s.env(), String::from(*text)),
            (String::from("PATH"), String::from("/bin")),
        ];
        let read = needed.clone().with_env(env).unwrap();
        assert_eq!(read.value(s.name()), Some(*value), "{}", s.name());
        assert_eq!(read.source(s.name()), Some(Source::Env));
    }
    let from_file = needed.with_file(b"fills.in_flight = 12\n").unwrap();
    let env = [("LONGSHORE_CACHE_FILLS_IN_FLIGHT", " 20 ")];
    let read = from_file.with_env(env).unwrap();
    assert_eq!(
        read.value("fills.in_flight"),
        Some(20),
        "the environment wins"
    );
}

#[test]
fn auto_is_read_and_worked_out() {
    let read = Settings::defaults()
        .with_file(b"serve.connections = 10\nserve.window = 3\nfills.waiters = auto\n")
        .unwrap();
    assert_eq!(read.is_auto("fills.waiters"), Some(true));
    assert_eq!(read.value("fills.waiters"), Some(30));
    assert_eq!(read.source("fills.waiters"), Some(Source::File { line: 3 }));
    let read = read.with_file(b"fills.waiters = 7\n").unwrap();
    assert_eq!(read.value("fills.waiters"), Some(7));
    let read = read
        .with_env([("LONGSHORE_CACHE_FILLS_WAITERS", "auto")])
        .unwrap();
    assert_eq!(read.is_auto("fills.waiters"), Some(true));
    let d = Settings::defaults();
    assert_eq!(d.value("store.log_most"), Some(16 << 20), "sixteen blocks");
    assert_eq!(d.value("fills.attempts"), Some(u64::from(u32::MAX)));
    assert_eq!(d.value("origins.connections"), Some(64));
    assert_eq!(d.value("no.such"), None);
}

#[test]
fn each_unit_reads_its_forms() {
    let cases: [(&str, &str, u64); 12] = [
        ("store.block", "1048576", 1 << 20),
        ("store.block", "1024KiB", 1 << 20),
        ("store.block", "1 MiB", 1 << 20),
        ("store.log_most", "2TiB", 2 << 40),
        ("store.log_most", "0", 0),
        ("serve.tick", "250ms", 250 * MS),
        ("fills.timeout", "0", 0),
        ("fills.timeout", "0s", 0),
        ("keys.reread", "24h", 24 * 3_600 * S),
        ("keys.reread", "90m", 90 * 60 * S),
        ("serve.tls", "false", 0),
        ("serve.window", "016", 16),
    ];
    for (name, text, value) in cases {
        let line = format!("{name}={text}");
        let read = Settings::defaults().with_file(line.as_bytes()).unwrap();
        assert_eq!(read.value(name), Some(value), "{line}");
    }
    let crlf = Settings::defaults()
        .with_file(b"serve.window = 2\r\n\r\n  # x\r\n")
        .unwrap();
    assert_eq!(crlf.value("serve.window"), Some(2));
}
