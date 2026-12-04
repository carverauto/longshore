// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What `describe` writes reads back to the same settings, and the
//! tables of the docs and the README are the table's.

use super::table::TABLE;
use super::value::{Range, Shown};
use super::{Settings, Source};

/// The settings `describe` writes, read back as a file.
fn read_back(settings: &Settings) -> Settings {
    let text = settings.describe().to_string();
    Settings::defaults().with_file(text.as_bytes()).unwrap()
}

#[test]
fn the_defaults_read_back_as_the_defaults() {
    assert_eq!(read_back(&Settings::defaults()), Settings::defaults());
}

#[test]
fn settings_from_a_file_and_the_environment_read_back() {
    let file =
        b"serve.connections = 10\nserve.window = 3\nfills.waiters = auto\nstore.block = 2MiB\n";
    let env = [
        ("LONGSHORE_CACHE_FILLS_IN_FLIGHT", "16"),
        ("LONGSHORE_CACHE_SERVE_HEAD_TIMEOUT", "1500ms"),
        ("LONGSHORE_CACHE_SERVE_TLS", "true"),
    ];
    let given = Settings::defaults()
        .with_file(file)
        .unwrap()
        .with_env(env)
        .unwrap();
    let back = read_back(&given);
    assert_eq!(back.values, given.values);
    for s in &TABLE {
        let was = given.source(s.name()) == Some(Source::Default);
        assert_eq!(
            back.source(s.name()) == Some(Source::Default),
            was,
            "{}",
            s.name()
        );
    }
    assert_eq!(back.check(), Ok(()));
    let text = given.describe().to_string();
    let window = "# serve.window: pieces of one answer's body on their way at once.\n\
                  #   count, 1 to 16; default 4.\n\
                  #   from the settings file, line 2.\n\
                  serve.window = 3\n";
    assert!(text.contains(window), "{text}");
    let tick = "#   duration, 1ms to 24h; default 10ms.\n# serve.tick = 10ms\n";
    assert!(text.contains(tick), "{text}");
    let fills =
        "#   from the environment, LONGSHORE_CACHE_FILLS_IN_FLIGHT.\nfills.in_flight = 16\n";
    assert!(text.contains(fills), "{text}");
    let waiters = "default auto (serve.connections times serve.window).\n\
                   #   now 30.\n\
                   #   from the settings file, line 3.\n\
                   fills.waiters = auto\n";
    assert!(text.contains(waiters), "{text}");
    assert!(text.contains("serve.head_timeout = 1500ms\n"), "{text}");
    assert!(text.contains("; needs serve.tls.\n"), "{text}");
}

#[test]
fn every_setting_given_reads_back() {
    let given = Settings::defaults()
        .with_file(super::read_tests::file().as_bytes())
        .unwrap();
    assert_eq!(read_back(&given).values, given.values);
}

/// The start of the docs' row of setting `s`: name, default, unit, range.
fn row(s: &super::Setting) -> String {
    let default = Shown {
        unit: s.unit(),
        value: s.default(),
    };
    format!(
        "| `{}` | {default} | {} | {} |",
        s.name(),
        s.unit().name(),
        Range(s)
    )
}

#[test]
fn the_module_docs_and_the_guide_have_a_row_of_every_setting() {
    let docs = include_str!("../settings.rs");
    let guide = include_str!("../../docs/cache.md");
    let missing: Vec<String> = TABLE
        .iter()
        .map(row)
        .filter(|r| !docs.contains(r.as_str()) || !guide.contains(r.as_str()))
        .collect();
    let all: Vec<String> = TABLE
        .iter()
        .map(|s| format!("{} {} |", row(s), s.meaning()))
        .collect();
    assert!(
        missing.is_empty(),
        "missing {missing:#?}; the table:\n{}",
        all.join("\n")
    );
}
