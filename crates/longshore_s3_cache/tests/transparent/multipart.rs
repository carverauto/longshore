// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Multipart uploads: CreateMultipartUpload with what describes the
//! object, UploadPart with its digests, UploadPartCopy, ListParts,
//! CompleteMultipartUpload (and an error inside its 200),
//! AbortMultipartUpload, ListMultipartUploads and GetPart (of parts of a
//! block or less, and of more), under each mode; each answer and what the
//! origin heard held to the origin's, and the object read back.

use crate::cases::{bytes, key, rounds, via, META};
use crate::front::BLOCK;
use crate::judge::{same_answer, same_relay, Via};
use crate::twin::{in_memory, Answer, Ask, Pair, Twin, PREFIXES};
use longshore_http_client::server::Behavior;

/// What a client sends with CreateMultipartUpload besides [`META`].
const CREATE: &str = "x-amz-server-side-encryption: AES256\r\n\
x-amz-checksum-algorithm: CRC64NVME\r\nx-amz-checksum-type: FULL_OBJECT\r\n\
x-amz-tagging: a=b\r\nx-amz-acl: private\r\nx-amz-object-lock-legal-hold: OFF\r\n\
x-amz-request-payer: requester\r\nx-amz-expected-bucket-owner: 111122223333\r\n";

/// The CRC-64/NVME header value of `bytes`.
fn crc64(bytes: &[u8]) -> String {
    let value = longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(bytes));
    String::from_utf8(value.to_vec()).unwrap()
}

/// The upload id in an InitiateMultipartUploadResult.
fn upload_id(doc: &[u8]) -> String {
    let text = String::from_utf8_lossy(doc);
    let at = text.find("<UploadId>").expect("an upload id") + "<UploadId>".len();
    let end = text[at..].find('<').unwrap() + at;
    text[at..end].to_string()
}

/// Begin an upload of `k` both ways, the create's query `create`: its id.
fn create(t: &mut Twin, k: &str, create: &str) -> String {
    let headers = format!("{META}{CREATE}");
    let target = format!("{k}{create}");
    let pair = t.pair(
        &Ask::of("POST", &format!("{k}?uploads="), &headers, b""),
        &Ask::of("POST", &target, &headers, b""),
    );
    same_relay(&format!("create {target}"), &pair);
    assert_eq!(pair.direct.status, 200, "{:?}", pair.direct);
    upload_id(&pair.direct.body)
}

/// Upload two parts of `k`: their ETags and bytes.
fn parts(t: &mut Twin, k: &str, id: &str) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (n, body) in [(1, bytes(1000)), (2, b"hello".to_vec())] {
        let headers = if n == 1 {
            format!(
                "x-amz-checksum-crc64nvme: {}\r\nx-amz-sdk-checksum-algorithm: CRC64NVME\r\n",
                crc64(&body)
            )
        } else {
            "Content-MD5: XUFAKrxLKna5cZ2REBfFkg==\r\nx-amz-request-payer: requester\r\n".into()
        };
        let target = format!("{k}?partNumber={n}&uploadId={id}");
        let pair = t.both(&Ask::of("PUT", &target, &headers, &body));
        same_relay(&format!("part {target}"), &pair);
        out.push((pair.direct.line("etag").unwrap().to_string(), body));
    }
    out
}

/// The CompleteMultipartUpload document of `parts`.
fn completion(parts: &[(String, Vec<u8>)]) -> String {
    let listed: String = parts
        .iter()
        .enumerate()
        .map(|(n, (etag, body))| {
            let tag = etag.replace('"', "&quot;");
            let sum = if n == 0 {
                format!("<ChecksumCRC64NVME>{}</ChecksumCRC64NVME>", crc64(body))
            } else {
                String::new()
            };
            format!(
                "<Part><PartNumber>{}</PartNumber><ETag>{tag}</ETag>{sum}</Part>",
                n + 1
            )
        })
        .collect();
    format!("<CompleteMultipartUpload>{listed}</CompleteMultipartUpload>")
}

/// Complete the upload `id` of `k` from `parts`, both ways.
fn complete(t: &mut Twin, k: &str, id: &str, parts: &[(String, Vec<u8>)]) {
    let doc = completion(parts);
    let whole: Vec<u8> = parts.iter().flat_map(|(_, b)| b.clone()).collect();
    let headers = format!(
        "x-amz-checksum-crc64nvme: {}\r\nx-amz-checksum-type: FULL_OBJECT\r\n\
         x-amz-request-payer: requester\r\nIf-None-Match: *\r\n",
        crc64(&whole)
    );
    let target = format!("{k}?uploadId={id}");
    let pair = t.both(&Ask::of("POST", &target, &headers, doc.as_bytes()));
    same_relay(&format!("complete {target}"), &pair);
}

/// A whole upload of `k` under each mode, the create's query `query`,
/// then the object read back.
fn upload(query: &str) {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let id = create(&mut t, &k, query);
        let parts = parts(&mut t, &k, &id);
        complete(&mut t, &k, &id, &parts);
        rounds(&mut t, &k, "", via(prefix));
        rounds(&mut t, &k, "x-amz-checksum-mode: ENABLED\r\n", via(prefix));
    }
}

#[test]
fn a_whole_upload_matches_the_origin_and_reads_back() {
    upload("?uploads=");
}

#[test]
fn a_whole_upload_created_as_sdks_write_it_matches_the_origin() {
    // The SDKs send `?uploads`, without `=`.
    upload("?uploads");
}

#[test]
fn an_upload_aborted_matches_the_origin() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let id = create(&mut t, &k, "?uploads=");
        let _: Vec<(String, Vec<u8>)> = parts(&mut t, &k, &id);
        let target = format!("{k}?uploadId={id}");
        let abort = t.both(&Ask::of(
            "DELETE",
            &target,
            "x-amz-request-payer: requester\r\n",
            b"",
        ));
        same_relay(&format!("abort {target}"), &abort);
        let part = format!("{k}?partNumber=3&uploadId={id}");
        let late = t.both(&Ask::of("PUT", &part, "", b"late"));
        same_relay(&format!("a part after {target}"), &late);
    }
}

#[test]
fn list_parts_is_relayed() {
    // The in-tree origin does not list parts, and answers 404; a cache
    // that relays answers the same.
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let id = create(&mut t, &k, "?uploads=");
        let _: Vec<(String, Vec<u8>)> = parts(&mut t, &k, &id);
        let target = format!("{k}?uploadId={id}&max-parts=10&part-number-marker=0");
        let pair = t.both(&Ask::get(&target, "x-amz-request-payer: requester\r\n"));
        same_relay(&format!("ListParts {target}"), &pair);
    }
}

#[test]
fn get_part_of_a_block_or_less_is_relayed_whole_and_never_served_from_the_cache() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let id = create(&mut t, &k, "?uploads=");
        let parts = parts(&mut t, &k, &id);
        // In progress, in both forms of the query: S3's and SigV4's.
        for (n, part) in ["part&", "part=&"].into_iter().enumerate() {
            let target = format!("{k}?{part}partNumber={}&uploadId={id}", n + 1);
            let pair = t.both(&Ask::get(&target, "x-amz-checksum-mode: ENABLED\r\n"));
            same_relay(&format!("GetPart {target}"), &pair);
            assert_eq!(pair.direct.status, 200, "{target}: {:?}", pair.direct);
        }
        // Completed, and the object read through the cache first, so that
        // a cache that served a part from what it holds would show.
        complete(&mut t, &k, &id, &parts);
        rounds(&mut t, &k, "", via(prefix));
        for (n, headers, status) in [(1, "", 200), (2, "Range: bytes=1-3\r\n", 206), (3, "", 404)] {
            let target = format!("{k}?part&partNumber={n}&uploadId={id}");
            let pair = t.both(&Ask::get(&target, headers));
            same_relay(&format!("GetPart {target} completed"), &pair);
            assert_eq!(pair.direct.status, status, "{target}: {:?}", pair.direct);
        }
    }
}

/// Upload two parts of `k` of more than a block each, with their
/// CRC-64/NVME if `sums`: their ETags and bytes.
fn big_parts(t: &mut Twin, k: &str, id: &str, sums: bool) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (n, len) in [
        (1u8, BLOCK as usize + BLOCK as usize / 2),
        (2, BLOCK as usize + 7),
    ] {
        let body: Vec<u8> = bytes(len).iter().map(|b| b.wrapping_add(n)).collect();
        let target = format!("{k}?partNumber={n}&uploadId={id}");
        let headers = if sums {
            format!("x-amz-checksum-crc64nvme: {}\r\n", crc64(&body))
        } else {
            String::new()
        };
        let pair = t.both(&Ask::of("PUT", &target, &headers, &body));
        same_relay(&format!("part {target}"), &pair);
        out.push((pair.direct.line("etag").unwrap().to_string(), body));
    }
    out
}

/// The GETs of a part the origin heard while the cache answered `pair`.
fn part_reads(pair: &Pair) -> usize {
    let heard = pair.heard_all.iter();
    heard
        .filter(|h| h.starts_with(b"GET ") && crate::judge::first_line(h).contains("part"))
        .count()
}

#[test]
fn get_part_of_more_than_a_block_is_relayed_in_blocks() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let id = create(&mut t, &k, "?uploads=");
        let parts = big_parts(&mut t, &k, &id, false);
        let edge = format!("Range: bytes={}-{}\r\n", BLOCK - 6, BLOCK + 9);
        let reads = [
            ("", 200),
            (edge.as_str(), 206),
            ("Range: bytes=-100\r\n", 206),
            ("Range: bytes=200000-200009\r\n", 416),
        ];
        for state in ["in progress", "completed"] {
            if state == "completed" {
                complete(&mut t, &k, &id, &parts);
            }
            for n in 1..=2 {
                let target = format!("{k}?part&partNumber={n}&uploadId={id}");
                for (headers, status) in reads {
                    let what = format!("GetPart {target} {headers:?} {state}");
                    let pair = t.both(&Ask::get(&target, headers));
                    same_answer(&what, &pair, Via::Relay, false);
                    assert_eq!(pair.direct.status, status, "{what}: {:?}", pair.direct);
                    // A hop's line, which the comparison leaves out.
                    let length = pair.cached.body.len().to_string();
                    let said = pair.cached.line("content-length");
                    assert_eq!(said, Some(length.as_str()), "{what}");
                    if status == 200 {
                        assert_eq!(pair.cached.body, parts[n - 1].1, "{what}");
                        // The first byte, then each of its two blocks.
                        assert_eq!(part_reads(&pair), 3, "{what}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_get_part_begins_with_its_first_byte_where_another_read_begins_with_a_head() {
    let mut t = in_memory();
    let k = key("raw/", "k");
    let _: Answer = t.seed(&k, META, &bytes(2 * BLOCK as usize));
    let id = create(&mut t, &k, "?uploads=");
    let _: Vec<(String, Vec<u8>)> = big_parts(&mut t, &k, &id, false);
    let first = |pair: &Pair| {
        let head = pair.heard_all.first().expect("the origin heard the read");
        let text = String::from_utf8_lossy(head).to_ascii_lowercase();
        (
            crate::judge::first_line(head)
                .split(' ')
                .next()
                .unwrap_or_default()
                .to_string(),
            text.contains("\r\nrange: bytes=0-0\r\n"),
        )
    };
    // A read of a key under no mode, kept nowhere: its HEAD first.
    let object = t.both(&Ask::get(&k, ""));
    assert_eq!(first(&object), ("HEAD".to_string(), false));
    let target = format!("{k}?part&partNumber=1&uploadId={id}");
    let part = t.both(&Ask::get(&target, ""));
    assert_eq!(first(&part), ("GET".to_string(), true));
}

#[test]
fn a_block_of_a_part_without_an_etag_is_not_taken_for_one() {
    let mut t = in_memory();
    let k = key("raw/", "k");
    let id = create(&mut t, &k, "?uploads=");
    let parts = big_parts(&mut t, &k, &id, false);
    let (size, block) = (parts[0].1.len(), BLOCK as usize);
    // The first byte as the origin gives it, then a first block whose
    // bytes are not the part's and that names no ETag.
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: {block}\r\n\
         Content-Range: bytes 0-{}/{size}\r\n\r\n",
        block - 1
    );
    let raw = [head.as_bytes(), &vec![0xab; block]].concat();
    t.cached.server.script(Behavior::Normal);
    t.cached
        .server
        .script(Behavior::Raw(Box::leak(raw.into_boxed_slice())));
    let target = format!("{k}?part&partNumber=1&uploadId={id}");
    let pair = t.both(&Ask::get(&target, ""));
    assert_eq!(pair.direct.status, 200);
    assert_ne!(pair.cached.status, 200, "{:?}", pair.cached.lines);
    assert!(
        !pair.cached.body.contains(&0xab),
        "bytes of no named part sent"
    );
}

#[test]
fn an_answer_to_the_first_byte_that_is_not_it_is_not_relayed_in_blocks() {
    let mut t = in_memory();
    let k = key("raw/", "k");
    let id = create(&mut t, &k, "?uploads=");
    let parts = big_parts(&mut t, &k, &id, false);
    let (etag, part) = (&parts[0].0, &parts[0].1);
    let size = part.len();
    // Another byte than the first, and the whole part, its range ignored.
    let other = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Length: 1\r\nETag: {etag}\r\n\
         Content-Range: bytes 5-5/{size}\r\n\r\n"
    );
    let other = [other.as_bytes(), &part[5..6]].concat();
    let whole = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nETag: {etag}\r\n\r\n");
    let whole = [whole.as_bytes(), part].concat();
    let target = format!("{k}?part&partNumber=1&uploadId={id}");
    for (what, raw) in [("another byte", other), ("the whole part", whole)] {
        t.cached
            .server
            .script(Behavior::Raw(Box::leak(raw.into_boxed_slice())));
        let pair = t.both(&Ask::get(&target, ""));
        // The first request, then the GetPart sent on whole: no block.
        assert_eq!(part_reads(&pair), 2, "{what}");
    }
}

#[test]
fn a_part_relayed_in_blocks_comes_without_its_checksum() {
    let mut t = in_memory();
    let k = key("raw/", "k");
    let id = create(&mut t, &k, "?uploads=");
    let parts = big_parts(&mut t, &k, &id, true);
    let target = format!("{k}?part&partNumber=1&uploadId={id}");
    let pair = t.both(&Ask::get(&target, "x-amz-checksum-mode: ENABLED\r\n"));
    assert_eq!((pair.direct.status, pair.cached.status), (200, 200));
    assert_eq!(pair.cached.body, parts[0].1);
    // S3 gives a part's checksum only with the whole part, and the cache
    // fetches it by ranges.
    assert!(pair.direct.line("x-amz-checksum-crc64nvme").is_some());
    assert_eq!(pair.cached.line("x-amz-checksum-crc64nvme"), None);
}

#[test]
fn list_multipart_uploads_is_relayed() {
    let mut t = in_memory();
    let _: String = create(&mut t, "imm/k", "?uploads=");
    let pair = t.both(&Ask::get("?uploads&prefix=imm%2F", ""));
    same_relay("ListMultipartUploads", &pair);
}

#[test]
fn upload_part_copy_matches_the_origin() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let src = key(prefix, "src");
        let _: Answer = t.seed(&src, META, &bytes(700));
        let k = key(prefix, "k");
        let id = create(&mut t, &k, "?uploads=");
        let headers = format!(
            "x-amz-copy-source: /bucket/{src}\r\nx-amz-copy-source-range: bytes=0-699\r\n\
             x-amz-copy-source-if-match: \"anything\"\r\n"
        );
        let target = format!("{k}?partNumber=1&uploadId={id}");
        let pair = t.both(&Ask::of("PUT", &target, &headers, b""));
        same_relay(&format!("UploadPartCopy {target}"), &pair);
    }
}

#[test]
fn an_error_inside_the_200_of_a_completion_is_passed_on_and_nothing_is_kept() {
    let mut t = in_memory();
    for prefix in PREFIXES {
        let k = key(prefix, "k");
        let id = create(&mut t, &k, "?uploads=");
        let parts = parts(&mut t, &k, &id);
        let doc = completion(&parts);
        t.script(Behavior::ErrorDocument(200, "InternalError"));
        let target = format!("{k}?uploadId={id}");
        let completed = t.both(&Ask::of("POST", &target, "", doc.as_bytes()));
        same_relay(&format!("complete {target}"), &completed);
        let _: Pair = t.both(&Ask::get(&k, ""));
        let head = t.both(&Ask::head(&k, ""));
        crate::judge::same_answer("HEAD after", &head, crate::judge::Via::Relay, true);
    }
}
