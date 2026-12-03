// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Encryption: SSE-S3 and SSE-KMS headers reach the origin and come back
//! on reads as the origin sends them; an object under a customer's key
//! (SSE-C) is never served to a request without that key, and every read
//! with a key is the origin's to judge.

use crate::cases::{bytes, carried_by_all, key, rounds, via, META};
use crate::judge::{same_answer, same_relay, Via};
use crate::twin::{in_memory, Answer, Ask, Pair, Twin, PREFIXES};

/// A customer's key, its algorithm and its MD5, as a client sends them.
const SSE_C: &str = "x-amz-server-side-encryption-customer-algorithm: AES256\r\n\
x-amz-server-side-encryption-customer-key: MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2Nzg5MDE=\r\n\
x-amz-server-side-encryption-customer-key-MD5: 8pTPXBx2cOdS9BbGLOUAkg==\r\n";
/// Another customer's key.
const OTHER_KEY: &str = "x-amz-server-side-encryption-customer-algorithm: AES256\r\n\
x-amz-server-side-encryption-customer-key: YWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXphYmNkZWY=\r\n\
x-amz-server-side-encryption-customer-key-MD5: ZGlmZmVyZW50a2V5bWQ1IQ==\r\n";
/// The lines of [`SSE_C`].
const SSE_C_LINES: [&str; 3] = [
    "x-amz-server-side-encryption-customer-algorithm: AES256",
    "x-amz-server-side-encryption-customer-key: MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2Nzg5MDE=",
    "x-amz-server-side-encryption-customer-key-MD5: 8pTPXBx2cOdS9BbGLOUAkg==",
];

/// PUT with `headers` through the cache and to the origin under each
/// mode, then read back.
fn put_and_read(headers: &str) -> Twin {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let pair = t.both(&Ask::of("PUT", &k, headers, &bytes(600)));
        same_relay(&format!("PUT {k}"), &pair);
        rounds(&mut t, &k, "", via(prefix));
    }
    t
}

#[test]
fn an_sse_s3_put_reads_back_as_at_the_origin() {
    let _: Twin = put_and_read("x-amz-server-side-encryption: AES256\r\n");
}

#[test]
fn an_sse_kms_put_reaches_the_origin_whole() {
    let _: Twin = put_and_read(
        "x-amz-server-side-encryption: aws:kms\r\n\
         x-amz-server-side-encryption-aws-kms-key-id: arn:aws:kms:us-east-1:111122223333:key/abcd\r\n\
         x-amz-server-side-encryption-context: eyJhIjoiYiJ9\r\n\
         x-amz-server-side-encryption-bucket-key-enabled: true\r\n",
    );
}

#[test]
fn an_sse_c_put_reaches_the_origin_with_its_key() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let pair = t.both(&Ask::of("PUT", &k, SSE_C, &bytes(600)));
        same_relay(&format!("PUT {k}"), &pair);
    }
}

#[test]
fn every_read_with_a_customers_key_is_asked_of_the_origin_with_the_key() {
    let mut found = Vec::new();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let mut t = in_memory();
        let _: Answer = t.seed(&k, &format!("{META}{SSE_C}"), &bytes(600));
        for n in 0..3 {
            let ask = if n == 1 {
                Ask::head(&k, SSE_C)
            } else {
                Ask::get(&k, SSE_C)
            };
            let pair = t.both(&ask);
            same_answer(&format!("{prefix} read {n}"), &pair, via(prefix), n == 1);
            if pair.heard_all.is_empty() {
                found.push(format!(
                    "{prefix} read {n}: served without asking the origin"
                ));
            }
            for head in carried_by_all(&pair, &SSE_C_LINES) {
                found.push(format!("{prefix} read {n}: {head} without the key"));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// An object PUT through the cache under a customer's key, read with
/// the key, then asked for `headers`: the origin refuses, as S3 does,
/// and the cache must pass the refusal on rather than serve its copy.
fn refused_after_keyed_reads(headers: &str) {
    let mut found = Vec::new();
    for prefix in ["imm/", "val/"] {
        let k = key(prefix, "k");
        let mut t = in_memory();
        let pair = t.both(&Ask::of("PUT", &k, SSE_C, &bytes(600)));
        same_relay("PUT", &pair);
        let _: Pair = t.both(&Ask::get(&k, SSE_C));
        let _: Pair = t.both(&Ask::get(&k, SSE_C));
        // The origin refuses a read without the object's key itself.
        let refused = t.both(&Ask::get(&k, headers));
        let diffs = crate::judge::answer_differences(&refused, Via::Relay, false);
        if !diffs.is_empty() {
            found.push(format!("{prefix}: {}", diffs.join("; ")));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn an_sse_c_object_is_never_served_to_a_read_without_its_key() {
    refused_after_keyed_reads("");
}

#[test]
fn an_sse_c_object_is_never_served_to_a_read_with_another_key() {
    refused_after_keyed_reads(OTHER_KEY);
}
