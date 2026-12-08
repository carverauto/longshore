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

/// The fixtures that keep every rule, the limits among them: they
/// compile.
const ACCEPTED: &[&str] = &["choices_most", "good", "levels_most", "states_most"];

/// A fixture, and what the compiler prints for it: the error's code, or
/// its text where it has none, and the names it gives. A place
/// (`file.rs:line:column`) is that of the name in the declaration, where
/// the contract has the error reported at the name. What begins with
/// `!` is what it must not print: the error of another rule.
const REFUSED: &[(&str, &[&str])] = &[
    (
        "top_unknown",
        &["error[E0599]", "`nowhere`", "top_unknown.rs:12:16"],
    ),
    (
        "initial_unknown",
        &["error[E0599]", "`nowhere`", "initial_unknown.rs:13:26"],
    ),
    (
        "history_unknown",
        &["error[E0599]", "`nowhere`", "history_unknown.rs:13:45"],
    ),
    (
        "choice_empty",
        &[
            "error: a choice ends in `[else]`: state `a`, signal `A`",
            "!error[E0080]",
        ],
    ),
    (
        "choice_malformed",
        &["error: no rules expected", "!a choice ends in"],
    ),
    (
        "choice_too_deep",
        &[
            "error[E0080]",
            "state `a` has a choice nested more than 15 deep",
        ],
    ),
    (
        "exit_twice",
        &[
            "error[E0080]",
            "state `a` has two entry, exit, initial or history items",
        ],
    ),
    (
        "initial_twice",
        &[
            "error[E0080]",
            "state `a` has two entry, exit, initial or history items",
        ],
    ),
    (
        "history_twice",
        &[
            "error[E0080]",
            "state `a` has two entry, exit, initial or history items",
        ],
    ),
    (
        "pass_plain",
        &[
            "error[E0080]",
            "state `b` leaves `A` to its parent as all it does with it",
        ],
    ),
    (
        "initial_to_itself",
        &[
            "error[E0080]",
            "the initial transition of `a` does not lead below it",
        ],
    ),
    (
        "unreachable_island",
        &["error[E0080]", "state `b` cannot be reached"],
    ),
    (
        "history_undeclared_in_a_branch",
        &[
            "error[E0080]",
            "state `c` enters the history of `a`, which declares none",
        ],
    ),
    (
        "word_as_a_guard",
        &[
            "error[E0080]",
            "`pass` is one of the notation's words",
            "!error[E0599]",
        ],
    ),
    (
        "word_as_an_entry_action",
        &[
            "error[E0080]",
            "`exit` is one of the notation's words",
            "!error[E0599]",
        ],
    ),
    (
        "target_unknown",
        &["error[E0599]", "`nowhere`", "target_unknown.rs:13:20"],
    ),
    (
        "parent_unknown",
        &[
            "error[E0599]",
            "`nowhere`",
            "parent_unknown.rs:13:14",
            "state `a` has a parent that is no state: `nowhere`",
        ],
    ),
    (
        "action_unknown",
        &["error[E0599]", "`missing`", "action_unknown.rs:13:19"],
    ),
    (
        "guard_unknown",
        &["error[E0599]", "`missing`", "guard_unknown.rs:13:20"],
    ),
    (
        "signal_unknown",
        &["error[E0599]", "`Z`", "signal_unknown.rs:13:15"],
    ),
    (
        "action_arguments",
        &["error[E0061]", "action_arguments.rs:13:19"],
    ),
    (
        "edge_arguments",
        &["error[E0061]", "edge_arguments.rs:13:23"],
    ),
    ("guard_result", &["error[E0308]", "expected `bool`"]),
    ("guard_mutable", &["error[E0308]", "`&mut Cx`"]),
    ("guard_as_action", &["error[E0308]", "found `()`"]),
    ("action_as_guard", &["error[E0308]", "`&mut Cx`"]),
    (
        "choice_without_else",
        &["error: a choice ends in `[else]`: state `a`, signal `A`"],
    ),
    (
        "choice_after_else",
        &["error: a choice ends in `[else]`: state `a`, signal `A`"],
    ),
    (
        "not_an_item",
        &["error: no rules expected", "not_an_item.rs:13:17"],
    ),
    ("state_twice", &["error[E0428]", "`a`"]),
    (
        "signal_twice_in_a_row",
        &["error[E0080]", "state `a` handles `A` twice"],
    ),
    (
        "signal_twice_in_two_rows",
        &["error[E0080]", "state `a` handles `A` twice"],
    ),
    (
        "guard_twice",
        &["error[E0080]", "state `a` has guard `ok` twice in a choice"],
    ),
    (
        "entry_twice",
        &[
            "error[E0080]",
            "state `a` has two entry, exit, initial or history items",
        ],
    ),
    (
        "items_out_of_order",
        &["error[E0080]", "the items of state `a` stand out of order"],
    ),
    (
        "parent_later",
        &[
            "error[E0080]",
            "state `b` is declared before its parent `a`",
        ],
    ),
    (
        "parent_interrupted",
        &[
            "error[E0080]",
            "state `d` is declared after `c`, which is not below its parent",
        ],
    ),
    (
        "initial_outside",
        &[
            "error[E0080]",
            "the initial transition of `a` does not lead below it",
        ],
    ),
    (
        "history_shallow_default",
        &[
            "error[E0080]",
            "the history of `a` has a default that is not a substate of it",
        ],
    ),
    (
        "history_deep_default",
        &[
            "error[E0080]",
            "the history of `a` has a default that is not a substate of it",
        ],
    ),
    (
        "initial_missing",
        &[
            "error[E0080]",
            "state `a` has substates and no initial transition",
        ],
    ),
    (
        "initial_in_a_leaf",
        &[
            "error[E0080]",
            "state `a` has an initial transition or a history and no substates",
        ],
    ),
    (
        "history_in_a_leaf",
        &[
            "error[E0080]",
            "state `a` has an initial transition or a history and no substates",
        ],
    ),
    (
        "history_undeclared",
        &[
            "error[E0080]",
            "state `c` enters the history of `a`, which declares none",
        ],
    ),
    (
        "unreachable",
        &["error[E0080]", "state `b` cannot be reached"],
    ),
    (
        "unreachable_below_a_parent",
        &["error[E0080]", "state `a2` cannot be reached"],
    ),
    (
        "pass_after_action",
        &[
            "error[E0080]",
            "state `b` leaves `A` to its parent after an action",
        ],
    ),
    (
        "pass_alone",
        &[
            "error[E0080]",
            "state `b` leaves `A` to its parent as all it does with it",
        ],
    ),
    (
        "word_as_a_state",
        &["error[E0080]", "`deep` is one of the notation's words"],
    ),
    (
        "word_as_an_action",
        &[
            "error[E0080]",
            "`shallow` is one of the notation's words",
            "!error[E0599]",
        ],
    ),
    (
        "too_deep",
        &["error[E0080]", "state `l16` lies more than 15 levels deep"],
    ),
    (
        "states_too_many",
        &["error[E0080]", "a machine has at most 255 states"],
    ),
    (
        "rows_too_many",
        &["error[E0080]", "a machine has at most 65,535 rows"],
    ),
];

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
