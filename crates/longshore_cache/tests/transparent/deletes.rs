// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! DeleteObject, with a version, MFA, governance bypass and conditions,
//! and DeleteObjects: the answers and what the origin heard held to the
//! origin's, and reads after them through the cache.

use crate::cases::{bytes, carried_by_all, key, rounds, via, META};
use crate::judge::{same_answer, same_relay, Via};
use crate::twin::{in_memory, raw, Answer, Ask, Pair, Twin, PREFIXES};

/// A twin with `k` under each mode, read through the cache.
fn read_once() -> Twin {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let _: Answer = t.seed(&k, META, &bytes(500));
        rounds(&mut t, &k, "", via(prefix));
    }
    t
}

/// A DELETE of `target` (the key and its query) with `headers` under
/// each mode, then a GET and a HEAD of the key.
fn delete_and_read(query: &str, headers: &str) {
    let mut t = read_once();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let target = format!("{k}{query}");
        let pair = t.both(&Ask::of("DELETE", &target, headers, b""));
        same_relay(&format!("DELETE {target}"), &pair);
        // Served from the cache where the object is still there and its
        // prefix keeps it, as a delete the origin refused leaves it.
        for ask in [Ask::get(&k, ""), Ask::head(&k, "")] {
            let read = t.both(&ask);
            same_answer("a read after", &read, via(prefix), ask.method == "HEAD");
        }
    }
}

#[test]
fn a_delete_then_reads_match_the_origin() {
    delete_and_read("", "");
}

#[test]
fn a_delete_of_a_version_with_mfa_bypass_and_conditions_reaches_the_origin_whole() {
    delete_and_read(
        "?versionId=sim-v0",
        "x-amz-mfa: arn:aws:iam::111122223333:mfa/u 123456\r\n\
         x-amz-bypass-governance-retention: true\r\n\
         If-Match: \"anything\"\r\n\
         x-amz-if-match-last-modified-time: Wed, 21 Oct 2015 07:28:00 GMT\r\n\
         x-amz-if-match-size: 500\r\n\
         x-amz-request-payer: requester\r\n\
         x-amz-expected-bucket-owner: 111122223333\r\n",
    );
}

/// S3's answer to a DELETE that left a delete marker.
const MARKED: &str =
    "HTTP/1.1 204 No Content\r\nx-amz-id-2: aWQy\r\nx-amz-request-id: 0A49CE4060975EAC\r\n\
Date: Wed, 01 Dec 2027 00:00:00 GMT\r\nx-amz-delete-marker: true\r\n\
x-amz-version-id: UIORUnfndfiufdisojhr398493jfdkjFJjkndnqUifhnw89493jJFJ\r\n\
x-amz-request-charged: requester\r\nServer: AmazonS3\r\nConnection: close\r\n\r\n";

#[test]
fn every_line_of_s3s_answer_to_a_delete_is_passed_on() {
    let mut t = read_once();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        t.script(raw(MARKED));
        let pair = t.both(&Ask::of("DELETE", &k, "", b""));
        same_relay(&format!("DELETE {k}"), &pair);
    }
}

/// The DeleteObjects document of `keys`, quiet or not.
fn listing(keys: &[String], quiet: bool) -> String {
    let objects: String = keys
        .iter()
        .map(|k| format!("<Object><Key>{k}</Key></Object>"))
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Delete xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
{objects}<Quiet>{quiet}</Quiet></Delete>"
    )
}

/// The headers a client sends with the DeleteObjects document `doc`.
fn delete_headers(doc: &str) -> String {
    let sum = longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(doc.as_bytes()));
    format!(
        "Content-Type: application/xml\r\nx-amz-sdk-checksum-algorithm: CRC64NVME\r\n\
         x-amz-checksum-crc64nvme: {}\r\nx-amz-bypass-governance-retention: true\r\n\
         x-amz-mfa: arn:aws:iam::111122223333:mfa/u 123456\r\nx-amz-request-payer: requester\r\n\
         x-amz-expected-bucket-owner: 111122223333\r\n",
        String::from_utf8(sum.to_vec()).unwrap()
    )
}

/// DeleteObjects of the key under each mode, `direct` and `cached` its
/// query each way; then a GET and a HEAD of each key.
fn delete_many(direct: &str, cached: &str) {
    let mut t = read_once();
    let keys: Vec<String> = PREFIXES.iter().map(|p| key(p, "k")).collect();
    let doc = listing(&keys, false);
    let headers = delete_headers(&doc);
    let pair = t.pair(
        &Ask::of("POST", direct, &headers, doc.as_bytes()),
        &Ask::of("POST", cached, &headers, doc.as_bytes()),
    );
    same_relay("DeleteObjects", &pair);
    for k in &keys {
        for ask in [Ask::get(k, ""), Ask::head(k, "")] {
            let read = t.both(&ask);
            same_answer(
                &format!("{k} after"),
                &read,
                Via::Relay,
                ask.method == "HEAD",
            );
        }
    }
}

#[test]
fn delete_objects_then_reads_match_the_origin() {
    delete_many("?delete=", "?delete=");
}

#[test]
fn delete_objects_as_sdks_write_its_query_matches_the_origin() {
    // The SDKs send `?delete`, without `=`; the in-tree origin knows the
    // other form, which means the same.
    delete_many("?delete=", "?delete");
}

#[test]
fn delete_objects_with_a_key_refused_keeps_that_key_readable() {
    let mut t = read_once();
    t.direct.server.deny_erase("val/");
    t.cached.server.deny_erase("val/");
    let keys: Vec<String> = PREFIXES.iter().map(|p| key(p, "k")).collect();
    let doc = listing(&keys, true);
    let headers = delete_headers(&doc);
    let pair = t.both(&Ask::of("POST", "?delete=", &headers, doc.as_bytes()));
    same_relay("DeleteObjects", &pair);
    let refused = key("val/", "k");
    rounds(&mut t, &refused, "", Via::Tier);
}

#[test]
fn delete_objects_carries_every_header_to_the_origin() {
    let mut t = read_once();
    let keys = vec![key("raw/", "k")];
    let doc = listing(&keys, true);
    let headers = delete_headers(&doc);
    let pair: Pair = t.both(&Ask::of("POST", "?delete=", &headers, doc.as_bytes()));
    let lines = ["x-amz-mfa: arn:aws:iam::111122223333:mfa/u 123456"];
    let missing = carried_by_all(&pair, &lines);
    assert!(missing.is_empty(), "{missing:?}");
}
