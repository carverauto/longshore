// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! CopyObject, with each directive, its conditions and a source under a
//! customer's key; the answers and what the origin heard held to the
//! origin's, and the copy read back through the cache.

use crate::cases::{bytes, key, rounds, via, META};
use crate::judge::same_relay;
use crate::twin::{in_memory, raw, Answer, Ask, Twin, PREFIXES};

/// A twin with `src` under each mode, described by [`META`].
fn with_sources() -> Twin {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let _: Answer = t.seed(&key(prefix, "src"), META, &bytes(800));
    }
    t
}

/// Copy `src` to `dst` under each mode with `headers` after the source,
/// then read `dst` back; with `cached_first`, `dst` is put and read
/// through the cache first, so that the cache holds what the copy
/// replaces.
fn copy_and_read(headers: &str, cached_first: bool) {
    let mut t = with_sources();
    for prefix in PREFIXES {
        let dst = key(prefix, "dst");
        if cached_first {
            let _: Answer = t.seed(&dst, "x-amz-meta-old: yes\r\n", &bytes(100));
            rounds(&mut t, &dst, "", via(prefix));
        }
        let copy = format!("x-amz-copy-source: /bucket/{prefix}src\r\n{headers}");
        let pair = t.both(&Ask::of("PUT", &dst, &copy, b""));
        same_relay(&format!("copy to {dst}"), &pair);
        rounds(&mut t, &dst, "", via(prefix));
    }
}

#[test]
fn a_copy_keeping_the_sources_metadata_reads_back_as_at_the_origin() {
    copy_and_read("x-amz-metadata-directive: COPY\r\n", false);
}

#[test]
fn a_copy_without_a_directive_reads_back_as_at_the_origin() {
    copy_and_read("", false);
}

#[test]
fn a_copy_replacing_the_metadata_reads_back_as_at_the_origin() {
    copy_and_read(
        "x-amz-metadata-directive: REPLACE\r\nContent-Type: image/png\r\n\
         x-amz-meta-new: value\r\nCache-Control: no-cache\r\n",
        false,
    );
}

#[test]
fn a_copy_over_an_object_the_cache_holds_reads_back_new() {
    copy_and_read("x-amz-metadata-directive: COPY\r\n", true);
}

#[test]
fn a_copy_replacing_metadata_over_an_object_the_cache_holds_reads_back_new() {
    copy_and_read(
        "x-amz-metadata-directive: REPLACE\r\nContent-Type: image/png\r\nx-amz-meta-new: v\r\n",
        true,
    );
}

#[test]
fn a_copy_onto_itself_replacing_metadata_reads_back_new() {
    let mut t = with_sources();
    for prefix in PREFIXES {
        let src = key(prefix, "src");
        rounds(&mut t, &src, "", via(prefix));
        let copy = format!(
            "x-amz-copy-source: /bucket/{src}\r\nx-amz-metadata-directive: REPLACE\r\n\
             Content-Type: application/json\r\nx-amz-meta-alpha: changed\r\n"
        );
        let pair = t.both(&Ask::of("PUT", &src, &copy, b""));
        same_relay(&format!("copy onto {src}"), &pair);
        rounds(&mut t, &src, "", via(prefix));
    }
}

#[test]
fn a_copy_with_tagging_conditions_and_class_reaches_the_origin_whole() {
    copy_and_read(
        "x-amz-tagging-directive: REPLACE\r\nx-amz-tagging: a=b\r\n\
         x-amz-copy-source-if-match: \"anything\"\r\n\
         x-amz-copy-source-if-none-match: \"other\"\r\n\
         x-amz-copy-source-if-modified-since: Tue, 20 Oct 2015 07:28:00 GMT\r\n\
         x-amz-copy-source-if-unmodified-since: Thu, 22 Oct 2015 07:28:00 GMT\r\n\
         x-amz-storage-class: STANDARD_IA\r\nx-amz-acl: private\r\n\
         x-amz-server-side-encryption: AES256\r\n\
         x-amz-source-expected-bucket-owner: 111122223333\r\n\
         x-amz-expected-bucket-owner: 111122223333\r\nx-amz-request-payer: requester\r\n",
        false,
    );
}

#[test]
fn a_copy_from_and_to_a_customers_key_reaches_the_origin_whole() {
    copy_and_read(
        "x-amz-copy-source-server-side-encryption-customer-algorithm: AES256\r\n\
         x-amz-copy-source-server-side-encryption-customer-key: MDEyMzQ1Njc4OTAxMjM0NTY3ODkwMTIzNDU2Nzg5MDE=\r\n\
         x-amz-copy-source-server-side-encryption-customer-key-MD5: 8pTPXBx2cOdS9BbGLOUAkg==\r\n\
         x-amz-server-side-encryption-customer-algorithm: AES256\r\n\
         x-amz-server-side-encryption-customer-key: YWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXphYmNkZWY=\r\n\
         x-amz-server-side-encryption-customer-key-MD5: ZGlmZmVyZW50a2V5bWQ1IQ==\r\n",
        false,
    );
}

#[test]
fn a_copy_from_a_missing_source_is_the_origins_refusal() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let dst = key(prefix, "dst");
        let copy = format!("x-amz-copy-source: /bucket/{prefix}missing\r\n");
        let pair = t.both(&Ask::of("PUT", &dst, &copy, b""));
        same_relay(&format!("copy to {dst}"), &pair);
    }
}

#[test]
fn a_copy_of_a_named_version_reaches_the_origin_whole() {
    // The in-tree origin knows no version in a copy source, and refuses;
    // what it heard is compared, and its refusal.
    let mut t = with_sources();
    for prefix in PREFIXES {
        let dst = key(prefix, "dst");
        let copy = format!("x-amz-copy-source: /bucket/{prefix}src?versionId=v1\r\n");
        let pair = t.both(&Ask::of("PUT", &dst, &copy, b""));
        same_relay(&format!("copy to {dst}"), &pair);
    }
}

/// S3's answer to a copy, with every line it may carry.
fn copied() -> String {
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<CopyObjectResult>\
<LastModified>2027-12-01T00:00:00.000Z</LastModified><ETag>&quot;9b2cf535f27731c974343645a3985328&quot;</ETag>\
<ChecksumCRC64NVME>M3eFcAZSQlc=</ChecksumCRC64NVME><ChecksumType>FULL_OBJECT</ChecksumType></CopyObjectResult>";
    format!(
        "HTTP/1.1 200 OK\r\nx-amz-id-2: aWQy\r\nx-amz-request-id: 0A49CE4060975EAC\r\n\
Date: Wed, 01 Dec 2027 00:00:00 GMT\r\nx-amz-copy-source-version-id: 3/L4kqtJlcpXroDTDmJ+rmSpXd3dIbrHY\r\n\
x-amz-version-id: QUpfdndhfd8438MNFDN93jdnJFkdmqnh893\r\nx-amz-expiration: expiry-date=\"Fri, 23 Dec 2027 00:00:00 GMT\", rule-id=\"r1\"\r\n\
x-amz-server-side-encryption: aws:kms\r\nx-amz-server-side-encryption-aws-kms-key-id: arn:aws:kms:us-east-1:1:key/k\r\n\
x-amz-server-side-encryption-bucket-key-enabled: true\r\nx-amz-request-charged: requester\r\n\
Content-Type: application/xml\r\nServer: AmazonS3\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{doc}",
        doc.len()
    )
}

#[test]
fn every_line_of_s3s_answer_to_a_copy_is_passed_on() {
    let mut t = with_sources();
    for prefix in PREFIXES {
        let dst = key(prefix, "dst");
        t.script(raw(&copied()));
        let copy = format!("x-amz-copy-source: /bucket/{prefix}src\r\n");
        let pair = t.both(&Ask::of("PUT", &dst, &copy, b""));
        same_relay(&format!("copy to {dst}"), &pair);
    }
}
