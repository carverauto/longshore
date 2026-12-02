// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Conditional reads, alone and combined as S3 orders them, on a miss and
//! on a hit, under each mode. The in-tree origin knows `If-Match` only:
//! where it ignores a condition S3 heeds, the cache's answer is held to
//! S3's rule (status, ETag, no body) instead of to the origin's.

use crate::cases::{bytes, key, via, META};
use crate::judge::answer_differences;
use crate::twin::{in_memory, Answer, Ask, Pair, PREFIXES};

/// What the object was last modified at, a day before and a day after.
const BEFORE: &str = "Tue, 20 Oct 2015 07:28:00 GMT";
const AFTER: &str = "Thu, 22 Oct 2015 07:28:00 GMT";
const MODIFIED: &str = "Wed, 21 Oct 2015 07:28:00 GMT";

/// What a conditional read must give.
#[derive(Clone, Copy)]
enum Want {
    /// What the origin gives.
    Origin,
    /// S3's answer, which the in-tree origin does not give: this status,
    /// the object's ETag and Last-Modified if 304, and no body.
    S3(u16),
}

/// The ways `answer` is not S3's `status` for an object at `etag`.
fn s3_differences(answer: &Answer, status: u16, etag: &str) -> Vec<String> {
    let mut out = Vec::new();
    if answer.status != status {
        out.push(format!("status {} where S3 gives {status}", answer.status));
    }
    if !answer.body.is_empty() && status == 304 {
        out.push(format!("a body of {} bytes on a 304", answer.body.len()));
    }
    if status == 304 {
        if answer.line("etag") != Some(etag) {
            out.push(format!("ETag {:?} on a 304", answer.line("etag")));
        }
        if answer.line("last-modified") != Some(MODIFIED) {
            out.push(format!(
                "Last-Modified {:?} on a 304",
                answer.line("last-modified")
            ));
        }
    }
    out
}

/// A read by `method` with the conditions `make` writes for the
/// object's ETag, under each mode, on a miss and then on a hit: every
/// difference, by mode.
fn conditional(method: &str, make: fn(&str) -> String, want: Want) {
    let mut found = Vec::new();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let mut t = in_memory();
        let etag = t
            .seed(&k, META, &bytes(1000))
            .line("etag")
            .unwrap()
            .to_string();
        let headers = make(&etag);
        for round in ["miss", "hit"] {
            if round == "hit" {
                let _: Pair = t.both(&Ask::get(&k, ""));
            }
            let ask = Ask::of(method, &k, &headers, b"");
            let pair = t.both(&ask);
            let diffs = match want {
                Want::Origin => answer_differences(&pair, via(prefix), method == "HEAD"),
                Want::S3(status) => s3_differences(&pair.cached, status, &etag),
            };
            if !diffs.is_empty() {
                found.push(format!("{prefix} {round}: {}", diffs.join("; ")));
            }
        }
    }
    assert!(
        found.is_empty(),
        "{method} with {}:\n{}",
        make("\"etag\"").replace("\r\n", "; "),
        found.join("\n")
    );
}

#[test]
fn if_match_of_the_etag_is_answered_as_the_origin_answers() {
    conditional("GET", |e| format!("If-Match: {e}\r\n"), Want::Origin);
}

#[test]
fn if_match_of_another_etag_is_the_origins_412() {
    conditional("GET", |_| "If-Match: \"other\"\r\n".into(), Want::Origin);
}

#[test]
fn a_head_with_if_match_of_another_etag_is_the_origins_412() {
    conditional("HEAD", |_| "If-Match: \"other\"\r\n".into(), Want::Origin);
}

#[test]
fn if_none_match_of_the_etag_is_s3s_304() {
    conditional("GET", |e| format!("If-None-Match: {e}\r\n"), Want::S3(304));
}

#[test]
fn a_head_with_if_none_match_of_the_etag_is_s3s_304() {
    conditional("HEAD", |e| format!("If-None-Match: {e}\r\n"), Want::S3(304));
}

#[test]
fn if_none_match_of_another_etag_is_answered_as_the_origin_answers() {
    conditional(
        "GET",
        |_| "If-None-Match: \"other\"\r\n".into(),
        Want::Origin,
    );
}

#[test]
fn if_modified_since_before_is_answered_as_the_origin_answers() {
    conditional(
        "GET",
        |_| format!("If-Modified-Since: {BEFORE}\r\n"),
        Want::Origin,
    );
}

#[test]
fn if_modified_since_after_is_s3s_304() {
    conditional(
        "GET",
        |_| format!("If-Modified-Since: {AFTER}\r\n"),
        Want::S3(304),
    );
}

#[test]
fn if_unmodified_since_before_is_s3s_412() {
    conditional(
        "GET",
        |_| format!("If-Unmodified-Since: {BEFORE}\r\n"),
        Want::S3(412),
    );
}

#[test]
fn if_unmodified_since_after_is_answered_as_the_origin_answers() {
    conditional(
        "GET",
        |_| format!("If-Unmodified-Since: {AFTER}\r\n"),
        Want::Origin,
    );
}

#[test]
fn if_match_true_wins_over_if_unmodified_since_false() {
    // S3: If-Match true and If-Unmodified-Since false is a 200.
    conditional(
        "GET",
        |e| format!("If-Match: {e}\r\nIf-Unmodified-Since: {BEFORE}\r\n"),
        Want::Origin,
    );
}

#[test]
fn if_match_false_with_if_unmodified_since_true_is_the_origins_412() {
    conditional(
        "GET",
        |_| format!("If-Match: \"other\"\r\nIf-Unmodified-Since: {AFTER}\r\n"),
        Want::Origin,
    );
}

#[test]
fn if_none_match_false_with_if_modified_since_true_is_s3s_304() {
    // S3: If-None-Match false and If-Modified-Since true is a 304.
    conditional(
        "GET",
        |e| format!("If-None-Match: {e}\r\nIf-Modified-Since: {BEFORE}\r\n"),
        Want::S3(304),
    );
}

#[test]
fn if_none_match_true_wins_over_if_modified_since_false() {
    // RFC 9110, which S3 follows: If-None-Match present, If-Modified-Since
    // is not looked at.
    conditional(
        "GET",
        |_| format!("If-None-Match: \"other\"\r\nIf-Modified-Since: {AFTER}\r\n"),
        Want::Origin,
    );
}

#[test]
fn a_ranged_read_with_if_match_of_another_etag_is_the_origins_412() {
    conditional(
        "GET",
        |_| "If-Match: \"other\"\r\nRange: bytes=0-9\r\n".into(),
        Want::Origin,
    );
}
