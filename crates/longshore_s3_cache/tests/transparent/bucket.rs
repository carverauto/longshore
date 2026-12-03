// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! ListObjectsV2 with every parameter and header, and the calls on an
//! object's subresources and on the bucket a client of S3 makes. Where
//! the in-tree origin does not answer a call, it is made to answer with
//! S3's own bytes (`Behavior::Raw`), so that what is compared is the
//! cache's passing on of S3's answer.

use crate::cases::{bytes, key, META};
use crate::judge::same_relay;
use crate::twin::{in_memory, raw, Answer, Ask, Twin, PREFIXES};

/// A twin with three objects under each mode.
fn listed() -> Twin {
    let mut t = in_memory();
    for prefix in PREFIXES {
        for name in ["a", "b/c", "d&e"] {
            let _: Answer = t.seed(&key(prefix, name), META, &bytes(100));
        }
    }
    t
}

#[test]
fn list_objects_v2_with_every_parameter_matches_the_origin() {
    let mut t = listed();
    for query in [
        "?list-type=2",
        "?list-type=2&prefix=imm%2F",
        "?list-type=2&prefix=val%2F&delimiter=%2F",
        "?list-type=2&max-keys=2",
        "?list-type=2&start-after=imm%2Fa",
        "?list-type=2&max-keys=1&continuation-token=t696d6d2f61",
        "?list-type=2&fetch-owner=true&encoding-type=url&prefix=raw%2F",
    ] {
        let pair = t.both(&Ask::get(query, ""));
        same_relay(query, &pair);
    }
}

#[test]
fn list_objects_v2_carries_every_header_to_the_origin() {
    let mut t = listed();
    let headers = "x-amz-request-payer: requester\r\n\
                   x-amz-expected-bucket-owner: 111122223333\r\n\
                   x-amz-optional-object-attributes: RestoreStatus\r\n";
    let pair = t.both(&Ask::get("?list-type=2&prefix=imm%2F", headers));
    same_relay("a listing with headers", &pair);
}

/// S3's answer of `status` with `doc` as an XML body, every line S3 sends.
fn s3_answer(status: &str, doc: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nx-amz-id-2: aWQy\r\nx-amz-request-id: 0A49CE4060975EAC\r\n\
Date: Wed, 01 Dec 2027 00:00:00 GMT\r\nx-amz-bucket-region: us-test-1\r\nx-amz-request-charged: requester\r\n\
Content-Type: application/xml\r\nServer: AmazonS3\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{doc}",
        doc.len()
    )
}

#[test]
fn every_line_of_s3s_listing_is_passed_on() {
    let mut t = listed();
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
<Name>bucket</Name><Prefix>imm/</Prefix><KeyCount>1</KeyCount><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>\
<Contents><Key>imm/a</Key><LastModified>2027-12-01T00:00:00.000Z</LastModified><ETag>&quot;0123&quot;</ETag>\
<ChecksumAlgorithm>CRC64NVME</ChecksumAlgorithm><ChecksumType>FULL_OBJECT</ChecksumType><Size>100</Size>\
<StorageClass>STANDARD</StorageClass></Contents></ListBucketResult>";
    t.script(raw(&s3_answer("200 OK", doc)));
    let pair = t.both(&Ask::get("?list-type=2&prefix=imm%2F", ""));
    same_relay("S3's listing", &pair);
}

/// A call S3 answers with `answer`, made both ways under each mode.
fn relayed(method: &str, query: &str, headers: &str, body: &[u8], answer: &str) {
    let mut t = listed();
    for prefix in PREFIXES {
        let target = format!("{}{query}", key(prefix, "a"));
        t.script(raw(answer));
        let pair = t.both(&Ask::of(method, &target, headers, body));
        same_relay(&format!("{method} {target}"), &pair);
    }
}

const TAGGING: &str =
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Tagging><TagSet><Tag><Key>a</Key>\
<Value>b</Value></Tag></TagSet></Tagging>";

#[test]
fn get_object_tagging_is_passed_on() {
    relayed("GET", "?tagging", "", b"", &s3_answer("200 OK", TAGGING));
}

#[test]
fn put_object_tagging_is_passed_on() {
    let headers = "Content-Type: application/xml\r\nContent-MD5: AAAAAAAAAAAAAAAAAAAAAA==\r\n";
    relayed(
        "PUT",
        "?tagging",
        headers,
        TAGGING.as_bytes(),
        &s3_answer("200 OK", ""),
    );
}

#[test]
fn delete_object_tagging_is_passed_on() {
    relayed(
        "DELETE",
        "?tagging",
        "",
        b"",
        &s3_answer("204 No Content", ""),
    );
}

#[test]
fn get_object_acl_is_passed_on() {
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<AccessControlPolicy><Owner><ID>o</ID></Owner>\
<AccessControlList></AccessControlList></AccessControlPolicy>";
    relayed("GET", "?acl", "", b"", &s3_answer("200 OK", doc));
}

#[test]
fn put_object_acl_is_passed_on() {
    relayed(
        "PUT",
        "?acl",
        "x-amz-acl: private\r\n",
        b"",
        &s3_answer("200 OK", ""),
    );
}

#[test]
fn get_object_attributes_is_passed_on() {
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<GetObjectAttributesResponse><ETag>0123</ETag>\
<ObjectSize>100</ObjectSize><StorageClass>STANDARD</StorageClass></GetObjectAttributesResponse>";
    let headers = "x-amz-object-attributes: ETag,ObjectSize,StorageClass,Checksum,ObjectParts\r\n\
                   x-amz-max-parts: 10\r\n";
    relayed(
        "GET",
        "?attributes",
        headers,
        b"",
        &s3_answer("200 OK", doc),
    );
}

#[test]
fn get_object_retention_and_legal_hold_are_passed_on() {
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Retention><Mode>GOVERNANCE</Mode>\
<RetainUntilDate>2030-01-01T00:00:00Z</RetainUntilDate></Retention>";
    relayed("GET", "?retention", "", b"", &s3_answer("200 OK", doc));
    let hold =
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<LegalHold><Status>ON</Status></LegalHold>";
    relayed("GET", "?legal-hold", "", b"", &s3_answer("200 OK", hold));
}

#[test]
fn restore_object_is_passed_on() {
    let doc = "<RestoreRequest><Days>1</Days></RestoreRequest>";
    relayed(
        "POST",
        "?restore",
        "",
        doc.as_bytes(),
        &s3_answer("202 Accepted", ""),
    );
}

/// A call on the bucket S3 answers with `answer`, made both ways.
fn on_bucket(method: &str, query: &str, answer: &str) {
    let mut t = listed();
    t.script(raw(answer));
    let pair = t.both(&Ask::of(method, query, "", b""));
    same_relay(&format!("{method} /{query}"), &pair);
}

#[test]
fn list_objects_v1_is_passed_on() {
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ListBucketResult><Name>bucket</Name>\
<Prefix></Prefix><Marker></Marker><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated></ListBucketResult>";
    on_bucket("GET", "?prefix=imm%2F&marker=", &s3_answer("200 OK", doc));
}

#[test]
fn list_object_versions_is_passed_on() {
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ListVersionsResult><Name>bucket</Name>\
<IsTruncated>false</IsTruncated></ListVersionsResult>";
    on_bucket("GET", "?versions&prefix=imm%2F", &s3_answer("200 OK", doc));
}

#[test]
fn head_bucket_is_passed_on() {
    on_bucket("HEAD", "", &s3_answer("200 OK", ""));
}

#[test]
fn get_bucket_location_is_passed_on() {
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<LocationConstraint>us-test-1</LocationConstraint>";
    on_bucket("GET", "?location", &s3_answer("200 OK", doc));
}
