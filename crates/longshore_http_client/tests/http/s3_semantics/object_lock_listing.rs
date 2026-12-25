// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Listings under Object Lock, where the table holds every version of a
//! key and its delete markers: a listing names each key once, by its
//! current version, in key order whatever the order they were stored in.

use super::object_lock::{LockWorld, BYPASS, CHECKSUM};
use super::origin::{request, with_body, Answer};
use longshore_http_client::server::{LockMode, LockPeriod};

/// A server that holds `a` and `b/1` in two versions each, `b/2` in one,
/// `c` deleted, `d` deleted and stored again, and a part of an upload in
/// progress. Each version of a key has a length of its own.
fn stored() -> LockWorld {
    let mut w = LockWorld::new(109, 16);
    w.server
        .enable_object_lock(Some((LockMode::Governance, LockPeriod::Days(1))));
    for (target, body) in [
        ("/b/1", "1"),
        ("/c", "1"),
        ("/a", "1"),
        ("/b/2", "1"),
        ("/b/1", "22"),
        ("/a", "333"),
        ("/d", "1"),
    ] {
        put(&mut w, target, body);
    }
    let _: String = delete(&mut w, "/d");
    put(&mut w, "/d", "4444");
    let begun = w.exchange(&request("POST", "/big?uploads=", &[]));
    assert_eq!(begun.status, "HTTP/1.1 200 OK");
    put(&mut w, "/big?partNumber=1&uploadId=sim-upload-1", "part");
    w
}

fn put(w: &mut LockWorld, target: &str, body: &str) {
    let answer = w.exchange(&with_body("PUT", target, &[CHECKSUM], body.as_bytes()));
    assert_eq!(answer.status, "HTTP/1.1 200 OK", "{target}");
}

/// Delete what `target` names; returns the version the answer names.
fn delete(w: &mut LockWorld, target: &str) -> String {
    let answer = w.exchange(&request("DELETE", target, &[BYPASS]));
    assert_eq!(answer.status, "HTTP/1.1 204 No Content", "{target}");
    answer.header("x-amz-version-id").unwrap().to_owned()
}

fn list(w: &mut LockWorld, query: &str) -> Answer {
    let answer = w.exchange(&request("GET", &format!("/?list-type=2{query}"), &[]));
    assert_eq!(answer.status, "HTTP/1.1 200 OK", "{query}");
    answer
}

/// The text between each `open` in `text` and the `<` after it.
fn values<'a>(text: &'a str, open: &str) -> Vec<&'a str> {
    text.split(open)
        .skip(1)
        .map(|rest| rest.split('<').next().unwrap())
        .collect()
}

/// The keys a listing names and their sizes, in its order.
fn entries(answer: &Answer) -> Vec<(&str, &str)> {
    let text = answer.text();
    let (keys, sizes) = (values(text, "<Key>"), values(text, "<Size>"));
    assert_eq!(keys.len(), sizes.len(), "{text}");
    keys.into_iter().zip(sizes).collect()
}

#[test]
fn a_listing_names_each_key_once_by_its_current_version() {
    let mut w = stored();
    let _: String = delete(&mut w, "/c");
    let all = list(&mut w, "");
    assert_eq!(
        entries(&all),
        [("a", "3"), ("b/1", "2"), ("b/2", "1"), ("d", "4")]
    );
    assert_eq!(values(all.text(), "<IsTruncated>"), ["false"]);
    let under = list(&mut w, "&prefix=b%2F");
    assert_eq!(entries(&under), [("b/1", "2"), ("b/2", "1")]);
    let after = list(&mut w, "&start-after=b%2F2");
    assert_eq!(entries(&after), [("d", "4")]);
    let rolled = list(&mut w, "&delimiter=%2F");
    assert_eq!(entries(&rolled), [("a", "3"), ("d", "4")]);
    assert_eq!(values(rolled.text(), "<Prefix>"), ["b/"]);
}

#[test]
fn pages_of_a_listing_pass_over_old_versions_and_deleted_keys() {
    let mut w = stored();
    let _: String = delete(&mut w, "/c");
    let mut query = "&max-keys=1".to_owned();
    for (entry, truncated) in [
        (("a", "3"), "true"),
        (("b/1", "2"), "true"),
        (("b/2", "1"), "true"),
        (("d", "4"), "false"),
    ] {
        let page = list(&mut w, &query);
        assert_eq!(entries(&page), [entry]);
        assert_eq!(values(page.text(), "<IsTruncated>"), [truncated]);
        if let [token] = values(page.text(), "<NextContinuationToken>")[..] {
            query = format!("&max-keys=1&continuation-token={token}");
        }
    }
}

#[test]
fn a_version_erased_for_good_leaves_the_one_before_it_in_the_listing() {
    let mut w = stored();
    let marker = delete(&mut w, "/c");
    let _: String = delete(&mut w, &format!("/c?versionId={marker}"));
    let newest = w.exchange(&request("HEAD", "/a", &[]));
    let version = newest.header("x-amz-version-id").unwrap();
    let _: String = delete(&mut w, &format!("/a?versionId={version}"));
    assert_eq!(
        entries(&list(&mut w, "")),
        [
            ("a", "1"),
            ("b/1", "2"),
            ("b/2", "1"),
            ("c", "1"),
            ("d", "4")
        ]
    );
}
