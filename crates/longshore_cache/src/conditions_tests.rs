// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The conditions of a read: each of S3's cases by hand, and by property
//! against a model of RFC 9110's rules over lists of tags.

use super::{check, Verdict};
use hegel::generators as gs;
use hegel::TestCase;
use longshore_http_client::head::parse_request;

/// The verdict on a GET with `headers`, of an object whose ETag is
/// `etag`.
fn verdict(headers: &str, etag: &str) -> Verdict {
    let head = format!("GET /b/k HTTP/1.1\r\nHost: s3\r\n{headers}\r\n");
    let buf = head.as_bytes();
    let parsed = parse_request(buf, 8192).unwrap().unwrap();
    check(parsed.fields(), buf, etag.as_bytes())
}

const ETAG: &str = "\"abc\"";

#[test]
fn no_condition_serves() {
    assert_eq!(verdict("", ETAG), Verdict::Serve);
    // The dates are not read.
    let dates = "If-Modified-Since: Wed, 21 Oct 2015 07:28:00 GMT\r\n\
                 If-Unmodified-Since: Wed, 21 Oct 2015 07:28:00 GMT\r\n";
    assert_eq!(verdict(dates, ETAG), Verdict::Serve);
}

#[test]
fn if_match_serves_on_a_match_and_fails_on_none() {
    assert_eq!(verdict("If-Match: \"abc\"\r\n", ETAG), Verdict::Serve);
    assert_eq!(
        verdict("If-Match: \"x\", \"abc\"\r\n", ETAG),
        Verdict::Serve
    );
    assert_eq!(verdict("If-Match: *\r\n", ETAG), Verdict::Serve);
    assert_eq!(verdict("If-Match: \"abd\"\r\n", ETAG), Verdict::Failed);
    // Several lines are one list.
    let lines = "If-Match: \"x\"\r\nIf-Match: \"abc\"\r\n";
    assert_eq!(verdict(lines, ETAG), Verdict::Serve);
}

#[test]
fn if_match_is_compared_strongly() {
    assert_eq!(verdict("If-Match: W/\"abc\"\r\n", ETAG), Verdict::Failed);
    assert_eq!(
        verdict("If-Match: \"abc\"\r\n", "W/\"abc\""),
        Verdict::Failed
    );
    assert_eq!(verdict("If-Match: *\r\n", "W/\"abc\""), Verdict::Serve);
}

#[test]
fn if_none_match_is_not_modified_on_a_weak_match() {
    assert_eq!(
        verdict("If-None-Match: \"abc\"\r\n", ETAG),
        Verdict::NotModified
    );
    assert_eq!(
        verdict("If-None-Match: W/\"abc\"\r\n", ETAG),
        Verdict::NotModified
    );
    assert_eq!(
        verdict("If-None-Match: \"x\" ,W/\"abc\"\r\n", ETAG),
        Verdict::NotModified
    );
    assert_eq!(verdict("If-None-Match: *\r\n", ETAG), Verdict::NotModified);
    assert_eq!(verdict("If-None-Match: \"x\"\r\n", ETAG), Verdict::Serve);
}

#[test]
fn if_match_failing_is_412_before_if_none_match_is_read() {
    let failing = "If-Match: \"x\"\r\nIf-None-Match: \"abc\"\r\n";
    assert_eq!(verdict(failing, ETAG), Verdict::Failed);
    let current = "If-Match: \"abc\"\r\nIf-None-Match: \"abc\"\r\n";
    assert_eq!(verdict(current, ETAG), Verdict::NotModified);
    let changed = "If-Match: \"abc\"\r\nIf-None-Match: \"x\"\r\n";
    assert_eq!(verdict(changed, ETAG), Verdict::Serve);
}

#[test]
fn tags_without_quotes_compare_as_with_them() {
    assert_eq!(verdict("If-Match: abc\r\n", ETAG), Verdict::Serve);
    assert_eq!(
        verdict("If-None-Match: abc\r\n", ETAG),
        Verdict::NotModified
    );
    assert_eq!(verdict("If-Match: \"abc\"\r\n", "abc"), Verdict::Serve);
}

#[test]
fn a_comma_inside_quotes_is_part_of_the_tag() {
    assert_eq!(verdict("If-Match: \"a,b\"\r\n", "\"a,b\""), Verdict::Serve);
    assert_eq!(verdict("If-Match: \"a,b\"\r\n", "\"a\""), Verdict::Failed);
}

#[test]
fn a_header_that_lists_no_tag_is_ignored() {
    assert_eq!(verdict("If-Match: , ,\r\n", ETAG), Verdict::Serve);
    assert_eq!(verdict("If-None-Match:\r\n", ETAG), Verdict::Serve);
}

/// A tag the model knows: one of a few opaque values, weak or strong.
#[derive(Clone, Copy, Debug)]
struct ModelTag {
    weak: bool,
    value: u8,
}

impl ModelTag {
    fn render(self) -> String {
        format!("{}\"t{}\"", if self.weak { "W/" } else { "" }, self.value)
    }
}

fn any_list(tc: &TestCase) -> Option<Vec<Option<ModelTag>>> {
    let present = tc.draw(gs::booleans());
    present.then(|| {
        let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        (0..n)
            .map(|_| {
                // None is `*`.
                tc.draw(gs::booleans()).then(|| ModelTag {
                    weak: tc.draw(gs::booleans()),
                    value: tc.draw(gs::integers::<u8>().min_value(0).max_value(2)),
                })
            })
            .collect()
    })
}

fn render(name: &str, list: Option<&[Option<ModelTag>]>) -> String {
    let Some(list) = list else {
        return String::new();
    };
    let shown: Vec<String> = list
        .iter()
        .map(|t| t.map_or("*".to_string(), ModelTag::render))
        .collect();
    format!("{name}: {}\r\n", shown.join(", "))
}

/// RFC 9110, section 13.2.2, for a GET of an object that is there.
fn model(
    held: ModelTag,
    if_match: Option<&[Option<ModelTag>]>,
    none: Option<&[Option<ModelTag>]>,
) -> Verdict {
    let strong = |t: &ModelTag| !t.weak && !held.weak && t.value == held.value;
    let weak = |t: &ModelTag| t.value == held.value;
    if let Some(list) = if_match {
        if !list.iter().any(|t| t.as_ref().is_none_or(strong)) {
            return Verdict::Failed;
        }
    }
    if let Some(list) = none {
        if list.iter().any(|t| t.as_ref().is_none_or(weak)) {
            return Verdict::NotModified;
        }
    }
    Verdict::Serve
}

#[hegel::test(derandomize = true, database = None::<String>)]
fn conditions_decide_as_a_model_of_the_rules(tc: TestCase) {
    let held = ModelTag {
        weak: tc.draw(gs::booleans()),
        value: tc.draw(gs::integers::<u8>().min_value(0).max_value(2)),
    };
    let (if_match, none) = (any_list(&tc), any_list(&tc));
    let headers =
        render("If-Match", if_match.as_deref()) + &render("If-None-Match", none.as_deref());
    let wanted = model(held, if_match.as_deref(), none.as_deref());
    assert_eq!(verdict(&headers, &held.render()), wanted, "{headers}");
}
