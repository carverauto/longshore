// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What describes each object, kept beside it: the lines the origin said,
//! whole and in order, or none; kept while the object is confirmed,
//! replaced when the origin says other lines of it, gone with its version,
//! and not known of a path taken back from a log until it is asked about.

use crate::restoring::stopped;
use crate::saving::sizes;
use crate::scripted::Scripted;
use crate::shelf::{path, Shelf};
use longshore_common::io::Limits;
use longshore_s3_cache::store::{StoreConfig, StoreSizes, HEADERS_DEFAULT};

type Lines<'a> = [(&'a [u8], &'a [u8]); 2];

const SAID: Lines<'static> = [(b"Content-Type", b"text/csv"), (b"x-amz-meta-a", b"1")];

#[test]
fn a_path_is_described_by_the_lines_given_until_its_version_changes() {
    let mut s = Shelf::new(2, 4);
    let v = s.learn_at(path("a"), "e", 10, 1).unwrap();
    assert_eq!(s.store.known(path("a")).unwrap().headers(), None, "not yet");
    assert!(s.store.describe(path("a"), v, SAID));
    let kept = &b"Content-Type: text/csv\r\nx-amz-meta-a: 1\r\n"[..];
    assert_eq!(s.store.known(path("a")).unwrap().headers(), Some(kept));
    // Confirmed at the same ETag and size: kept.
    assert_eq!(s.learn_at(path("a"), "e", 10, 2), Ok(v));
    assert_eq!(s.store.known(path("a")).unwrap().headers(), Some(kept));
    // Other lines at the same ETag: they replace the old.
    let other: Lines<'_> = [(b"Content-Type", b"image/png"), (b"Expires", b"0")];
    assert!(s.store.describe(path("a"), v, other));
    let replaced = s.store.known(path("a")).unwrap().headers();
    assert_eq!(
        replaced,
        Some(&b"Content-Type: image/png\r\nExpires: 0\r\n"[..])
    );
    // Another version: nothing is known of what describes it.
    let new = s.learn_at(path("a"), "f", 10, 3).unwrap();
    assert_eq!(s.store.known(path("a")).unwrap().headers(), None);
    assert!(!s.store.describe(path("a"), v, SAID), "of a version left");
    assert!(!s.store.describe(path("b"), new, SAID), "of no path");
    s.store.undescribe(path("a"), new);
    assert_eq!(s.store.known(path("a")).unwrap().headers(), None);
}

#[test]
fn lines_that_do_not_fit_or_are_no_header_leave_none_known() {
    let mut s = Shelf::new(2, 4);
    let v = s.learn_at(path("a"), "e", 10, 1).unwrap();
    assert!(s.store.describe(path("a"), v, SAID));
    let long = vec![b'v'; HEADERS_DEFAULT as usize];
    let too_long: [(&[u8], &[u8]); 1] = [(b"x-amz-meta-big", &long)];
    assert!(!s.store.describe(path("a"), v, too_long));
    assert_eq!(
        s.store.known(path("a")).unwrap().headers(),
        None,
        "never cut"
    );
    let broken: [(&[u8], &[u8]); 1] = [(b"x-amz-meta-a", b"1\r\nInjected: 2")];
    assert!(!s.store.describe(path("a"), v, broken));
    assert_eq!(s.store.known(path("a")).unwrap().headers(), None);
    let none: [(&[u8], &[u8]); 0] = [];
    assert!(
        s.store.describe(path("a"), v, none),
        "an object with no lines"
    );
    assert_eq!(s.store.known(path("a")).unwrap().headers(), Some(&b""[..]));
}

#[test]
fn a_room_too_large_is_refused_at_plan() {
    let sizes = StoreSizes::new(2, 4).with_headers_max(60 * 1024 + 1);
    let refused = StoreConfig::plan(Limits::BASE.with_small_buffer_size(1024), sizes);
    assert_eq!(refused.err(), Some(longshore_s3_cache::ConfigError::Paths));
}

#[test]
fn a_path_taken_back_from_a_log_is_not_described_until_asked_about() {
    let (mut d, v) = stopped();
    assert!(d.s.store.describe(path("a"), v, SAID));
    let mut next = d.killed(sizes(), Scripted::default());
    next.open();
    let known = next.s.store.known(path("a")).expect("taken back");
    assert_eq!(
        known.headers(),
        None,
        "its lines are the origin's to say again"
    );
}
