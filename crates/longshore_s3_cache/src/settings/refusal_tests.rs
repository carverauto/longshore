// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Each refusal, naming the setting, the source and the line.

use super::{Settings, SettingsError, SettingsFault, Source};

fn file(text: &str) -> SettingsError {
    Settings::defaults().with_file(text.as_bytes()).unwrap_err()
}

fn checked(text: &str) -> SettingsError {
    let read = Settings::defaults().with_file(text.as_bytes()).unwrap();
    let env: [(&str, &str); 0] = [];
    let refused = read.clone().with_env(env).unwrap_err();
    assert_eq!(read.check(), Err(refused.clone()));
    refused
}

fn env(vars: &[(&str, &str)]) -> SettingsError {
    Settings::defaults()
        .with_env(vars.iter().copied())
        .unwrap_err()
}

fn said(e: &SettingsError) -> (SettingsFault, &str, Option<u32>) {
    (e.fault(), e.name(), e.line())
}

#[test]
fn a_line_out_of_form_is_refused_with_its_line() {
    let e = file("# first\n\nserve.window 8\n");
    assert_eq!(said(&e), (SettingsFault::Line, "serve.window 8", Some(3)));
    assert_eq!(
        e.to_string(),
        "settings file, line 3: `serve.window 8` is not `name = value`"
    );
    assert_eq!(said(&file("= 8")), (SettingsFault::Line, "= 8", Some(1)));
}

#[test]
fn an_unknown_name_is_refused_in_the_file_and_in_the_environment() {
    let e = file("serve.windows = 8\n");
    assert_eq!(said(&e), (SettingsFault::Unknown, "serve.windows", Some(1)));
    let var = env(&[("LONGSHORE_CACHE_SERVE_WINDOWS", "8")]);
    assert_eq!(
        said(&var),
        (
            SettingsFault::Unknown,
            "LONGSHORE_CACHE_SERVE_WINDOWS",
            None
        )
    );
    assert_eq!(var.source(), Source::Env);
    let lower = env(&[("LONGSHORE_CACHE_serve_window", "8")]);
    assert_eq!(lower.fault(), SettingsFault::Unknown, "upper case only");
    assert_eq!(
        lower.to_string(),
        "environment: `LONGSHORE_CACHE_serve_window` is no setting"
    );
}

#[test]
fn a_value_out_of_form_is_refused() {
    let cases = [
        "serve.window = 8x",
        "serve.window = -1",
        "serve.window =",
        "serve.window = 8 8",
        "serve.head_timeout = 5",
        "serve.head_timeout = 5 days",
        "store.block = 1.5MiB",
        "store.block = 1mib",
        "serve.tls = yes",
        "fills.in_flight = auto",
        "store.seed = 18446744073709551616",
        "store.log_most = 20000000TiB",
    ];
    for text in cases {
        let e = file(text);
        assert_eq!(e.fault(), SettingsFault::Malformed, "{text}");
        assert_eq!(e.line(), Some(1));
    }
    let e = file("serve.window = 8x");
    assert_eq!(e.value(), "8x");
    assert_eq!(
        e.to_string(),
        "settings file, line 1: serve.window = `8x`: not a count value"
    );
    let var = env(&[("LONGSHORE_CACHE_SERVE_TICK", "soon")]);
    assert_eq!(
        (var.fault(), var.name()),
        (SettingsFault::Malformed, "serve.tick")
    );
    assert_eq!(
        var.to_string(),
        "environment, LONGSHORE_CACHE_SERVE_TICK: serve.tick = `soon`: not a duration value"
    );
}

#[test]
fn a_value_outside_its_range_is_refused() {
    let cases = [
        "serve.window = 17",
        "serve.window = 0",
        "serve.connections = 0",
        "serve.connections = 4294967296",
        "store.block = 96KiB",
        "store.block = 32MiB",
        "store.key_max = 1025",
        "store.headers_max = 61KiB",
        "uploads.parts = 10001",
        "serve.tick = 0s",
        "fills.timeout = 25h",
        "tls.buffer = 16KiB",
        "origins.count = 65536",
        "origins.connections = 1431655766",
    ];
    for text in cases {
        let e = file(text);
        assert_eq!(e.fault(), SettingsFault::Range, "{text}");
    }
    assert_eq!(
        file("store.block = 96KiB").to_string(),
        "settings file, line 1: store.block = 96KiB: outside 64KiB to 16MiB, a power of two"
    );
    assert_eq!(
        file("serve.tick = 0s").to_string(),
        "settings file, line 1: serve.tick = 0s: outside 1ms to 24h"
    );
}

#[test]
fn a_setting_given_twice_is_refused_at_its_second_line() {
    let e = file("serve.window = 2\n# again\nserve.window = 2\n");
    assert_eq!(said(&e), (SettingsFault::Twice, "serve.window", Some(3)));
    let twice = [
        ("LONGSHORE_CACHE_SERVE_WINDOW", "2"),
        ("LONGSHORE_CACHE_SERVE_WINDOW", "3"),
    ];
    let var = env(&twice);
    assert_eq!(
        (var.fault(), var.name()),
        (SettingsFault::Twice, "serve.window")
    );
}

#[test]
fn a_setting_with_no_effect_is_refused() {
    let cases = [
        ("store.drives = 2", "store.drives", "store.disk_chunks"),
        ("tls.buffer = 128KiB", "tls.buffer", "serve.tls"),
        (
            "uploads.count = 0\nuploads.parts = 2",
            "uploads.parts",
            "uploads.count",
        ),
        ("origins.requests = 8", "origins.requests", "origins.count"),
        (
            "store.disk_chunks = 8\nstore.save = true",
            "store.save",
            "store.log",
        ),
    ];
    for (text, name, other) in cases {
        let e = checked(text);
        assert_eq!(
            (e.fault(), e.name(), e.other()),
            (SettingsFault::Unused, name, Some(other))
        );
    }
    assert_eq!(
        checked("\nstore.drives = 2").to_string(),
        "settings file, line 2: store.drives has no effect while store.disk_chunks is 0 or false"
    );
    // A setting the environment turns on is not refused for the file.
    let read = Settings::defaults()
        .with_file(b"tls.buffer = 128KiB\n")
        .unwrap();
    let read = read
        .with_env([("LONGSHORE_CACHE_SERVE_TLS", "true")])
        .unwrap();
    assert_eq!(
        read.limits(longshore_common::io::Limits::BASE)
            .buffer_size(),
        128 << 10
    );
}

#[test]
fn settings_that_contradict_are_refused_naming_the_one_given_last() {
    let cases = [
        (
            "origins.count = 1\norigins.requests = 4",
            "origins.requests",
            "fills.in_flight",
            2,
        ),
        (
            "store.disk_chunks = 2\nstore.drives = 3",
            "store.drives",
            "store.disk_chunks",
            2,
        ),
        (
            "store.disk_chunks = 512\nstore.log = true\nstore.save = true",
            "store.save",
            "store.disk_chunks",
            3,
        ),
        (
            "serve.window = 16\nserve.connections = 4294967295",
            "serve.connections",
            "serve.window",
            2,
        ),
        (
            "serve.connections = 4294967295\nserve.window = 16",
            "serve.window",
            "serve.connections",
            2,
        ),
        (
            "uploads.count = 300000000",
            "uploads.count",
            "uploads.parts",
            1,
        ),
        (
            "origins.count = 65535\norigins.connections = 1431655765",
            "origins.connections",
            "origins.count",
            2,
        ),
    ];
    for (text, name, other, line) in cases {
        let e = checked(text);
        let got = (e.fault(), e.name(), e.other(), e.line());
        assert_eq!(
            got,
            (SettingsFault::Contradiction, name, Some(other), Some(line)),
            "{text}"
        );
    }
}

#[test]
fn a_contradiction_the_environment_makes_names_its_variable() {
    let read = Settings::defaults()
        .with_file(b"origins.count = 1\n")
        .unwrap();
    let e = read
        .with_env([("LONGSHORE_CACHE_FILLS_IN_FLIGHT", "100")])
        .unwrap_err();
    let got = (e.fault(), e.name(), e.other(), e.source());
    assert_eq!(
        got,
        (
            SettingsFault::Contradiction,
            "fills.in_flight",
            Some("origins.requests"),
            Source::Env
        )
    );
    assert_eq!(
        e.to_string(),
        "environment, LONGSHORE_CACHE_FILLS_IN_FLIGHT: fills.in_flight = 100 contradicts \
         origins.requests: each origin's store must take as many operations as the fills, \
         in flight and raced, have at it"
    );
}

#[test]
fn variables_not_the_caches_are_passed_over() {
    let vars = [
        ("PATH", "/bin"),
        ("LONGSHORE_OTHER", "x"),
        ("LONGSHORE_CACHE", "y"),
    ];
    assert_eq!(
        Settings::defaults().with_env(vars),
        Ok(Settings::defaults())
    );
}
