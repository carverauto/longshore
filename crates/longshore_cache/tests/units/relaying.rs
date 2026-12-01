// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A write relayed whole, each byte to and from the origin seen: every
//! end-to-end header of the client's goes on with it (its conditions,
//! its encryption, its checksum in place of the cache's own), and every
//! header of the origin's answer, and its refusal's document, comes back.

use crate::writes::{origin_said, relaying};

/// The head of what was sent to the origin, as text, its names in lower
/// case.
fn head_of(sent: &[u8]) -> String {
    let end = sent.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    String::from_utf8(sent[..end].to_vec())
        .unwrap()
        .to_ascii_lowercase()
}

#[test]
fn a_put_carries_every_header_of_the_clients_and_answers_with_every_one_of_the_origins() {
    let mut b = relaying(1);
    let put = b"PUT /bucket/obj HTTP/1.1\r\nHost: cache.test\r\nContent-Length: 4\r\n\
Content-Type: text/plain\r\nCache-Control: no-cache\r\nx-amz-meta-a: 1\r\n\
x-amz-server-side-encryption: AES256\r\nx-amz-checksum-crc32: 2PKHOQ==\r\n\
If-Match: \"old\"\r\nx-amz-tagging: k=v\r\n\r\nbody";
    b.deliver(0, put);
    let answer = b"HTTP/1.1 200 OK\r\nETag: \"new\"\r\nx-amz-version-id: v1\r\n\
x-amz-server-side-encryption: AES256\r\nx-amz-checksum-crc32: 2PKHOQ==\r\n\
x-amz-request-id: r1\r\nContent-Length: 0\r\n\r\n";
    let sent = head_of(&origin_said(&mut b, answer));
    for line in [
        "content-type: text/plain\r\n",
        "cache-control: no-cache\r\n",
        "x-amz-meta-a: 1\r\n",
        "x-amz-server-side-encryption: aes256\r\n",
        "x-amz-checksum-crc32: 2pkhoq==\r\n",
        "if-match: \"old\"\r\n",
        "x-amz-tagging: k=v\r\n",
    ] {
        assert!(sent.contains(line), "{line:?} in {sent}");
    }
    assert!(
        !sent.contains("crc64nvme"),
        "no checksum of the cache's own: {sent}"
    );
    assert!(
        !sent.contains("cache.test"),
        "the hop's own host stays: {sent}"
    );
    let got = String::from_utf8(b.sent(0)).unwrap();
    assert_eq!(
        got,
        "HTTP/1.1 200 OK\r\nETag: \"new\"\r\nx-amz-version-id: v1\r\n\
         x-amz-server-side-encryption: AES256\r\nx-amz-checksum-crc32: 2PKHOQ==\r\n\
         x-amz-request-id: r1\r\nContent-Length: 0\r\n\r\n"
    );
}

#[test]
fn a_refusal_comes_back_with_the_origins_lines_and_document_whole() {
    let mut b = relaying(1);
    let put = b"PUT /bucket/obj HTTP/1.1\r\nHost: cache.test\r\nContent-Length: 1\r\n\
If-None-Match: *\r\n\r\nx";
    b.deliver(0, put);
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>PreconditionFailed</Code>\
<Message>At least one of the pre-conditions you specified did not hold</Message>\
<Condition>If-None-Match</Condition><RequestId>r2</RequestId></Error>";
    let answer = format!(
        "HTTP/1.1 412 Precondition Failed\r\nContent-Type: application/xml\r\n\
         x-amz-request-id: r2\r\nContent-Length: {}\r\n\r\n{doc}",
        doc.len()
    );
    let sent = head_of(&origin_said(&mut b, answer.as_bytes()));
    assert!(sent.contains("if-none-match: *\r\n"), "{sent}");
    let got = String::from_utf8(b.sent(0)).unwrap();
    assert_eq!(
        got,
        format!(
            "HTTP/1.1 412 Precondition Failed\r\nContent-Type: application/xml\r\n\
             x-amz-request-id: r2\r\nContent-Length: {}\r\n\r\n{doc}",
            doc.len()
        )
    );
}

#[test]
fn an_upload_begun_carries_its_metadata_and_the_origins_lines_come_back() {
    let mut b = relaying(1);
    let begin = b"POST /bucket/big?uploads HTTP/1.1\r\nHost: cache.test\r\n\
Content-Type: video/mp4\r\nx-amz-meta-camera: two\r\nx-amz-storage-class: STANDARD_IA\r\n\r\n";
    b.deliver(0, begin);
    let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<InitiateMultipartUploadResult>\
<Bucket>origin</Bucket><Key>big</Key><UploadId>u1</UploadId></InitiateMultipartUploadResult>";
    let answer = format!(
        "HTTP/1.1 200 OK\r\nx-amz-abort-date: Wed, 28 Oct 2026 00:00:00 GMT\r\n\
         x-amz-abort-rule-id: r\r\nContent-Type: application/xml\r\nContent-Length: {}\r\n\r\n{doc}",
        doc.len()
    );
    let sent = head_of(&origin_said(&mut b, answer.as_bytes()));
    for line in [
        "content-type: video/mp4\r\n",
        "x-amz-meta-camera: two\r\n",
        "x-amz-storage-class: standard_ia\r\n",
    ] {
        assert!(sent.contains(line), "{line:?} in {sent}");
    }
    let got = String::from_utf8(b.sent(0)).unwrap();
    assert!(
        got.starts_with(
            "HTTP/1.1 200 OK\r\nx-amz-abort-date: Wed, 28 Oct 2026 00:00:00 GMT\r\n\
             x-amz-abort-rule-id: r\r\nContent-Type: application/xml\r\n"
        ),
        "{got}"
    );
    // The client's bucket and key, and the origin's upload.
    assert!(got.contains("<Bucket>bucket</Bucket><Key>big</Key><UploadId>u1</UploadId>"));
}

#[test]
fn a_condition_on_a_delete_is_refused_and_not_dropped() {
    let mut b = relaying(1);
    let delete = b"DELETE /bucket/obj HTTP/1.1\r\nHost: cache.test\r\nIf-Match: \"e\"\r\n\r\n";
    let got = b.exchange(0, delete);
    assert!(got.starts_with("HTTP/1.1 501 Not Implemented\r\n"), "{got}");
    let mut other = relaying(1);
    let governed = b"DELETE /bucket/obj HTTP/1.1\r\nHost: cache.test\r\n\
x-amz-bypass-governance-retention: true\r\n\r\n";
    let refused = other.exchange(0, governed);
    assert!(
        refused.starts_with("HTTP/1.1 501 Not Implemented\r\n"),
        "{refused}"
    );
}
