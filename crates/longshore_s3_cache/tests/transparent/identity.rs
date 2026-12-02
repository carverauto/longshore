// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Reads that name a version, ask for checksums, override the answer's
//! headers, name a part, pay for the request or name the bucket's owner;
//! and the origin's 403.

use crate::cases::{agree, bytes, carried_by_all, key, rounds, seeded, via, META};
use crate::judge::{answer_differences, same_answer, Via};
use crate::twin::{in_memory, Answer, Ask, Pair, Twin, PREFIXES};

/// The CRC-64/NVME header value of `bytes`, as S3 writes it.
fn crc64(bytes: &[u8]) -> String {
    let value = longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(bytes));
    String::from_utf8(value.to_vec()).unwrap()
}

#[test]
fn a_versioned_object_reads_with_its_version_id_under_each_mode() {
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let mut t = seeded(in_memory().versioned(), &k, META, 1000);
        rounds(&mut t, &k, "", via(prefix));
    }
}

#[test]
fn a_read_of_the_current_version_by_its_id_matches_the_origin() {
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let mut t = seeded(in_memory().versioned(), &k, META, 1000);
        let named = format!("{k}?versionId=sim-v1");
        rounds(&mut t, &named, "", via(prefix));
    }
}

#[test]
fn a_read_of_a_version_replaced_around_the_cache_matches_the_origin() {
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let mut t = seeded(in_memory().versioned(), &k, META, 1000);
        let named = format!("{k}?versionId=sim-v1");
        let _: Pair = agree(
            &mut t,
            "v1 while current",
            &Ask::get(&named, ""),
            via(prefix),
        );
        let replaced = bytes(900);
        for side in 0..2 {
            let put = Ask::of("PUT", &k, META, &replaced);
            assert_eq!(t.origin_only(side, &put).status, 200);
        }
        let _: Pair = agree(&mut t, "v1 replaced", &Ask::get(&named, ""), Via::Relay);
        let _: Pair = agree(&mut t, "v1 HEAD", &Ask::head(&named, ""), Via::Relay);
    }
}

#[test]
fn an_object_stored_with_a_checksum_is_read_with_it_only_when_asked() {
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let body = bytes(1000);
        let sum = format!("x-amz-checksum-crc64nvme: {}\r\n", crc64(&body));
        let mut t = in_memory();
        let _: Answer = t.seed(&k, &format!("{META}{sum}"), &body);
        rounds(&mut t, &k, "", via(prefix));
        rounds(&mut t, &k, "x-amz-checksum-mode: ENABLED\r\n", via(prefix));
        rounds(&mut t, &k, "", via(prefix));
    }
}

#[test]
fn checksum_mode_asked_first_then_not_matches_the_origin() {
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let body = bytes(1000);
        let sum = format!("x-amz-checksum-crc64nvme: {}\r\n", crc64(&body));
        let mut t = in_memory();
        let _: Answer = t.seed(&k, &sum, &body);
        rounds(&mut t, &k, "x-amz-checksum-mode: ENABLED\r\n", via(prefix));
        rounds(&mut t, &k, "", via(prefix));
        let range = "x-amz-checksum-mode: ENABLED\r\nRange: bytes=0-99\r\n";
        let _: Pair = agree(&mut t, "a range", &Ask::get(&k, range), via(prefix));
    }
}

#[test]
fn an_object_stored_with_a_sha256_reads_with_it() {
    let sha = "x-amz-checksum-sha256: n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg=\r\n";
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let mut t = seeded(in_memory(), &k, sha, 1000);
        rounds(&mut t, &k, "", via(prefix));
    }
}

/// Every override S3 takes in a GET's query, its header and its value.
const OVERRIDES: [(&str, &str, &str); 6] = [
    ("response-content-type", "content-type", "image/png"),
    ("response-content-language", "content-language", "fr"),
    (
        "response-expires",
        "expires",
        "Fri, 01 Jan 2049 00:00:00 GMT",
    ),
    ("response-cache-control", "cache-control", "no-store"),
    (
        "response-content-disposition",
        "content-disposition",
        "inline",
    ),
    ("response-content-encoding", "content-encoding", "gzip"),
];

#[test]
fn each_response_override_is_answered_as_s3_answers_it() {
    let k = key("imm/", "k");
    let mut t = seeded(in_memory(), &k, META, 1000);
    for (query, name, value) in OVERRIDES {
        let encoded = value
            .replace(' ', "%20")
            .replace(',', "%2C")
            .replace('/', "%2F");
        let asked = format!("{k}?{query}={encoded}");
        // The origin's answer to the plain GET, its header as S3 overrides it.
        let mut pair = t.pair(&Ask::get(&k, ""), &Ask::get(&asked, ""));
        for line in &mut pair.direct.lines {
            if line.0 == name {
                line.1 = value.to_string();
            }
        }
        same_answer(&asked, &pair, Via::Tier, false);
    }
}

#[test]
fn a_read_by_part_number_reaches_the_origin() {
    // The in-tree origin knows no part numbers of an object, and answers
    // 404; a cache that relays answers the same.
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let mut t = seeded(in_memory(), &k, META, 1000);
        let part = format!("{k}?partNumber=1");
        let _: Pair = agree(&mut t, "GET part 1", &Ask::get(&part, ""), Via::Relay);
        let _: Pair = agree(&mut t, "HEAD part 1", &Ask::head(&part, ""), Via::Relay);
    }
}

/// A read with `line` (`name: value`) under each mode, on a miss and a
/// hit: the answers held to the origin's, and every request the origin
/// heard for it carrying the line.
fn carried(line: &str) {
    let mut found = Vec::new();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let mut t = seeded(in_memory(), &k, META, 1000);
        for ask in [Ask::get(&k, ""), Ask::head(&k, "")] {
            let headers = format!("{line}\r\n");
            let asked = Ask::of(ask.method, &k, &headers, b"");
            let pair = t.both(&asked);
            found.extend(answer_differences(&pair, via(prefix), ask.method == "HEAD"));
            for head in carried_by_all(&pair, &[line]) {
                found.push(format!("{prefix}: the origin heard {head} without {line}"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn request_payer_reaches_the_origin_on_every_request_made_for_a_read() {
    carried("x-amz-request-payer: requester");
}

#[test]
fn expected_bucket_owner_reaches_the_origin_on_every_request_made_for_a_read() {
    carried("x-amz-expected-bucket-owner: 111122223333");
}

/// A twin whose origins take no key the cache or its clients have.
fn refusing() -> Twin {
    let mut t = in_memory();
    t.direct.server.allow_access_keys(&["NOBODY"]);
    t.cached.server.allow_access_keys(&["NOBODY"]);
    t
}

#[test]
fn the_origins_403_is_passed_on_for_reads_under_each_mode() {
    for prefix in PREFIXES {
        let mut t = refusing();
        let k = key(prefix, "k");
        let _: Pair = agree(&mut t, "GET refused", &Ask::get(&k, ""), Via::Relay);
        let _: Pair = agree(&mut t, "HEAD refused", &Ask::head(&k, ""), Via::Relay);
    }
}

#[test]
fn the_origins_403_is_passed_on_for_writes_under_each_mode() {
    for prefix in PREFIXES {
        let mut t = refusing();
        let k = key(prefix, "k");
        let put = Ask::of("PUT", &k, META, b"hello");
        let stored = t.both(&put);
        same_answer("PUT refused", &stored, Via::Relay, false);
        let erased = t.both(&Ask::of("DELETE", &k, "", b""));
        same_answer("DELETE refused", &erased, Via::Relay, false);
    }
}
