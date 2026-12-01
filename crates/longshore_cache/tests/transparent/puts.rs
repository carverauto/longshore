// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! PutObject with every header S3 takes, under each mode: the answer and
//! what the origin heard held to the origin's, then a GET and a HEAD of
//! the object through the cache held to the origin's.

use crate::cases::{agree, bytes, key, rounds, via, META};
use crate::judge::{same_relay, Via};
use crate::twin::{in_memory, Ask, Pair, Twin, PREFIXES};

/// PUT `body` with `headers` at `name` under each mode, then read it
/// back: everything held to the origin's.
fn put_and_read(name: &str, headers: &str, body: &[u8]) -> Twin {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, name);
        let pair = t.both(&Ask::of("PUT", &k, headers, body));
        same_relay(&format!("PUT {k}"), &pair);
        rounds(&mut t, &k, "", via(prefix));
    }
    t
}

#[test]
fn a_put_with_every_content_header_and_metadata_reads_back_as_at_the_origin() {
    let _: Twin = put_and_read("k", META, &bytes(1000));
}

#[test]
fn a_put_with_many_metadata_headers_reads_back_as_at_the_origin() {
    let many: String = (0..40)
        .map(|n| format!("x-amz-meta-field-{n:02}: value number {n}\r\n"))
        .collect();
    let _: Twin = put_and_read("k", &many, &bytes(700));
}

#[test]
fn a_put_with_metadata_near_s3s_2_kib_reads_back_as_at_the_origin() {
    // Four values of 480 bytes and their names: just under 2 KiB.
    let big: String = (0..4)
        .map(|n| format!("x-amz-meta-big-{n}: {}\r\n", "v".repeat(480)))
        .collect();
    let _: Twin = put_and_read("k", &big, &bytes(700));
}

#[test]
fn a_put_with_metadata_past_what_the_origin_keeps_is_its_400() {
    // The in-tree origin keeps 3 KiB of describing lines, and refuses
    // more with MetadataTooLarge as S3 refuses more than 2 KiB.
    let mut t = in_memory();
    let huge: String = (0..8)
        .map(|n| format!("x-amz-meta-huge-{n}: {}\r\n", "w".repeat(400)))
        .collect();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let pair = t.both(&Ask::of("PUT", &k, &huge, b"hello"));
        same_relay(&format!("PUT {k}"), &pair);
        let _: Pair = t.both(&Ask::get(&k, ""));
    }
}

#[test]
fn a_put_with_encoded_and_non_ascii_metadata_reads_back_as_at_the_origin() {
    let text = "x-amz-meta-encoded: =?UTF-8?B?w6TDtsO8IGdyw7zDn2U=?=\r\n\
                x-amz-meta-raw: gr\u{fc}\u{df}e \u{263a}\r\n\
                x-amz-meta-spaces:   padded  value  \r\n\
                X-Amz-Meta-MixedCase: Case\r\n";
    let _: Twin = put_and_read("k", text, &bytes(500));
}

#[test]
fn a_put_with_tagging_storage_class_acl_and_grants_reaches_the_origin_whole() {
    let headers = "x-amz-tagging: project=alpha&team=b%20c\r\n\
                   x-amz-storage-class: GLACIER_IR\r\n\
                   x-amz-acl: bucket-owner-full-control\r\n\
                   x-amz-grant-read: id=\"79a59df900b949e55d96a1e698fbacedfd6e09d98eacf8f8d5218e7cd47ef2be\"\r\n\
                   x-amz-grant-read-acp: uri=\"http://acs.amazonaws.com/groups/global/AllUsers\"\r\n\
                   x-amz-grant-write-acp: emailAddress=\"a@example.com\"\r\n\
                   x-amz-grant-full-control: id=\"111122223333\"\r\n";
    let _: Twin = put_and_read("k", headers, &bytes(300));
}

#[test]
fn a_put_with_object_lock_and_a_redirect_reaches_the_origin_and_reads_back() {
    let headers = "x-amz-object-lock-mode: GOVERNANCE\r\n\
                   x-amz-object-lock-retain-until-date: 2030-01-01T00:00:00.000Z\r\n\
                   x-amz-object-lock-legal-hold: ON\r\n\
                   x-amz-website-redirect-location: https://example.com/x\r\n\
                   Content-MD5: XUFAKrxLKna5cZ2REBfFkg==\r\n";
    let _: Twin = put_and_read("k", headers, b"hello");
}

#[test]
fn a_put_with_its_own_checksums_reaches_the_origin_and_reads_back() {
    let body = bytes(1000);
    let sum = longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(&body));
    let headers = format!(
        "x-amz-sdk-checksum-algorithm: CRC64NVME\r\n\
         x-amz-checksum-crc64nvme: {}\r\n",
        String::from_utf8(sum.to_vec()).unwrap()
    );
    let mut t = put_and_read("k", &headers, &body);
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        rounds(&mut t, &k, "x-amz-checksum-mode: ENABLED\r\n", via(prefix));
    }
}

#[test]
fn a_put_whose_checksum_is_wrong_is_the_origins_400() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let wrong = "x-amz-checksum-crc64nvme: AAAAAAAAAAA=\r\n";
        let pair = t.both(&Ask::of("PUT", &k, wrong, &bytes(100)));
        same_relay(&format!("PUT {k}"), &pair);
        let _: Pair = t.both(&Ask::get(&k, ""));
    }
}

#[test]
fn a_put_without_a_checksum_reads_back_with_checksum_mode_as_at_the_origin() {
    // The cache may add a checksum of its own to the PUT it relays; the
    // origin then keeps one the client never sent.
    let mut t = put_and_read("k", "", &bytes(400));
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        rounds(&mut t, &k, "x-amz-checksum-mode: ENABLED\r\n", via(prefix));
    }
}

#[test]
fn a_put_with_other_checksum_algorithms_reaches_the_origin_whole() {
    let headers = "x-amz-sdk-checksum-algorithm: SHA256\r\n\
                   x-amz-checksum-sha256: n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg=\r\n\
                   x-amz-checksum-crc32: AAAAAA==\r\n\
                   x-amz-checksum-crc32c: AAAAAA==\r\n\
                   x-amz-checksum-sha1: AAAAAAAAAAAAAAAAAAAAAAAAAAA=\r\n";
    let _: Twin = put_and_read("k", headers, &bytes(200));
}

#[test]
fn a_put_paying_and_naming_the_owner_reaches_the_origin_whole() {
    let headers = "x-amz-request-payer: requester\r\n\
                   x-amz-expected-bucket-owner: 111122223333\r\n";
    let _: Twin = put_and_read("k", headers, &bytes(200));
}

#[test]
fn a_put_if_none_match_on_a_key_that_exists_is_the_origins_412() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let _: crate::twin::Answer = t.seed(&k, META, &bytes(300));
        let _: Pair = t.both(&Ask::get(&k, ""));
        let pair = t.both(&Ask::of("PUT", &k, "If-None-Match: *\r\n", b"new"));
        same_relay(&format!("PUT {k} if none"), &pair);
        rounds(&mut t, &k, "", via(prefix));
    }
}

#[test]
fn a_put_if_none_match_on_a_new_key_is_stored() {
    let _: Twin = put_and_read("k", "If-None-Match: *\r\n", &bytes(300));
}

#[test]
fn a_put_if_match_reaches_the_origin() {
    // S3 refuses a PUT whose If-Match names another ETag with 412; the
    // in-tree origin does not look, so only what it heard is compared.
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let _: crate::twin::Answer = t.seed(&k, META, &bytes(300));
        let pair = t.both(&Ask::of("PUT", &k, "If-Match: \"other\"\r\n", b"new"));
        same_relay(&format!("PUT {k} if match"), &pair);
        rounds(&mut t, &k, "", via(prefix));
    }
}

#[test]
fn a_put_over_an_object_read_through_the_cache_reads_back_new() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let _: crate::twin::Answer = t.seed(&k, META, &bytes(300));
        rounds(&mut t, &k, "", via(prefix));
        let other = "Content-Type: image/png\r\nx-amz-meta-gamma: three\r\n";
        let pair = t.both(&Ask::of("PUT", &k, other, &bytes(250)));
        same_relay(&format!("PUT {k} again"), &pair);
        rounds(&mut t, &k, "", via(prefix));
    }
}

#[test]
#[ignore = "limit: a PUT of more than one block (the `block` setting, at most 16 MiB) is refused before its body is read; relaying it needs request bodies of several buffers"]
fn a_put_too_large_for_one_request_is_answered_as_the_origin_answers() {
    // Three and a half blocks: the most a client of the rig can send.
    let big = bytes(crate::front::OBJECT_MOST as usize - 32 * 1024);
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "big");
        let pair = t.both(&Ask::of("PUT", &k, "", &big));
        same_relay(&format!("PUT {k}"), &pair);
        let _: Pair = agree(&mut t, "after", &Ask::get(&k, ""), Via::Relay);
    }
}
