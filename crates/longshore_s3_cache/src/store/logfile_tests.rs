// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The names a log keeps: its own, the temporary one a new log has until
//! it is whole, and the directory of each file a planned stop syncs.

use super::Log;

/// A log of a tier of two drives whose files take paths of 16 bytes.
fn log() -> Log {
    Log::new(16, 2, (0, 1))
}

#[test]
fn a_new_log_is_named_after_the_log_until_it_is_whole() {
    let mut named = log();
    assert!(named.name("/tier.log"));
    assert_eq!(
        (named.path(), named.new_path()),
        ("/tier.log", "/tier.log.new")
    );
    // Named again, it is the later name.
    assert!(named.name("/t"));
    assert_eq!((named.path(), named.new_path()), ("/t", "/t.new"));
}

#[test]
fn a_name_is_taken_if_its_temporary_name_fits_too() {
    // Twelve bytes and the four of ".new" are the sixteen there are.
    assert!(log().name("/abcdefghijk"));
    assert!(!log().name("/abcdefghijkl"), "one byte too long");
    assert!(!log().name(""), "no name");
    let mut refused = log();
    assert!(refused.name("/a"));
    assert!(!refused.name("/abcdefghijkl"));
    assert_eq!(refused.path(), "/a", "a name refused changes nothing");
}

#[test]
fn each_file_has_its_directory_in_a_room_of_its_own() {
    let mut dirs = log();
    dirs.dir_of(0, "/a/one.cache");
    dirs.dir_of(1, "/bb/two.cache");
    dirs.dir_of(2, "/tier.log");
    assert_eq!(
        [dirs.dir_path(0), dirs.dir_path(1), dirs.dir_path(2)],
        ["/a", "/bb", "/"]
    );
    // A file named with no directory lies in the one the process is in.
    dirs.dir_of(1, "two.cache");
    assert_eq!([dirs.dir_path(0), dirs.dir_path(1)], ["/a", "."]);
    assert_eq!(dirs.dir_path(9), "", "no such file");
}
