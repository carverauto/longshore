// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The checks at compile time (contract S3): every chart in
//! `tests/fixtures/bin` but `good` breaks one rule, and the compiler must
//! refuse it with that rule's code and names. The fixtures are made a
//! package in the target directory, with this crate as its one dependency,
//! and `cargo check` runs on it once; nothing is fetched and nothing is
//! written beside the sources.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::refused::{ACCEPTED, REFUSED};

/// The fixtures' names: every file of `tests/fixtures/bin`.
fn fixtures(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("bin"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "rs"))
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Make the fixtures a package in `package`: a manifest that names each
/// by its path, and this crate by its.
fn package(package: &Path, dir: &Path, names: &[String]) {
    let krate = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut manifest = String::from(
        "[package]\nname = \"chart_fixtures\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\
         publish = false\n\n[workspace]\n\n",
    );
    writeln!(
        manifest,
        "[lib]\npath = '{}'\n\n[dependencies]\nlongshore_statechart = {{ path = '{}' }}",
        dir.join("lib.rs").display(),
        krate.display()
    )
    .unwrap();
    for name in names {
        let path = dir.join("bin").join(format!("{name}.rs"));
        writeln!(
            manifest,
            "\n[[bin]]\nname = \"{name}\"\npath = '{}'",
            path.display()
        )
        .unwrap();
    }
    std::fs::create_dir_all(package).unwrap();
    std::fs::write(package.join("Cargo.toml"), manifest).unwrap();
}

/// `cargo check` on the package with `args`: whether it passed, and what
/// it printed, its messages as JSON lines that each name the fixture they
/// are of; with none of the flags this test's own build was given.
fn check(package: &Path, args: &[&str]) -> (bool, String) {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| String::from("cargo"));
    let output = Command::new(cargo)
        .args(["check", "--offline", "--color", "never"])
        .arg("--message-format=json")
        .args(args)
        .arg("--manifest-path")
        .arg(package.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(package.join("target"))
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET")
        .output()
        .unwrap();
    let mut printed = String::from_utf8_lossy(&output.stdout).into_owned();
    printed.push_str(&String::from_utf8_lossy(&output.stderr));
    (output.status.success(), printed)
}

/// What the compiler printed for the fixture `name`, if it refused it:
/// every message cargo names as that fixture's, as JSON. Taken by the
/// fixture each message names, not by where it falls among the others,
/// which depends on the order cargo finishes them in.
fn printed_for(printed: &str, name: &str) -> Option<String> {
    let target = format!("\"name\":\"{name}\"");
    let of_it: Vec<&str> = printed
        .lines()
        .filter(|l| l.contains("\"reason\":\"compiler-message\"") && l.contains(&target))
        .collect();
    of_it
        .iter()
        .any(|l| l.contains("\"level\":\"error\""))
        .then(|| of_it.join("\n"))
}

#[test]
fn every_rule_broken_is_refused_with_its_code_and_its_names() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let package_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("chart_fixtures");
    let names = fixtures(&dir);
    package(&package_dir, &dir, &names);
    // Every fixture is listed here, and everything listed is a fixture.
    let mut listed: Vec<&str> = REFUSED.iter().map(|(name, _)| *name).collect();
    listed.extend(ACCEPTED);
    listed.sort_unstable();
    assert_eq!(names, listed);

    // The chart that keeps every rule compiles: the fixtures fail for
    // their rules, and not for how they are built.
    let (good, said) = check(&package_dir, &["--bin", "good"]);
    assert!(good, "{said}");

    let (all, printed) = check(&package_dir, &["--bins", "--keep-going"]);
    assert!(!all, "{printed}");
    for name in ACCEPTED {
        assert!(
            printed_for(&printed, name).is_none(),
            "`{name}`:\n{printed}"
        );
    }
    for (name, needles) in REFUSED {
        let Some(part) = printed_for(&printed, name) else {
            panic!("`{name}` compiled:\n{printed}");
        };
        for needle in *needles {
            let (wanted, text) = needle
                .strip_prefix('!')
                .map_or((true, *needle), |rest| (false, rest));
            assert_eq!(
                part.contains(text),
                wanted,
                "`{name}`: `{needle}`, in what the compiler printed:\n{part}"
            );
        }
    }
}
