// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A caller's own headers: every header given with a write, a copy, a
//! part, a completion or a read goes to the store as given and signed, and
//! one the store would send itself for the same thing gives way to it. The
//! server checks every signature against the bytes that arrived, and each
//! request head is kept here as it arrived to be read back. Submitting and
//! running are done with allocation forbidden.

#[cfg(test)]
mod common;
use common::*;
use core::cell::RefCell;
use longshore_s3::options::Options;
use longshore_s3::report::{End, Limit, Put, Report};

const ONCE: Limit = Limit::new(1, None);
const LEN: u32 = 1000;
const HEAD_KEPT: usize = 16 * 1024;

thread_local! {
    /// The head of the last request the server received.
    static LAST: RefCell<([u8; HEAD_KEPT], usize)> = const { RefCell::new(([0; HEAD_KEPT], 0)) };
}

#[cfg(test)]
/// Keep the request's head, then check its signature as a store does.
fn keep_and_verify(
    method: &[u8],
    target: &[u8],
    head: &[u8],
    fields: &longshore_http_client::head::Fields,
) -> bool {
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        let n = head.len().min(HEAD_KEPT);
        last.0[..n].copy_from_slice(&head[..n]);
        last.1 = n;
    });
    signing::verify_sigv4(method, target, head, fields)
}

#[cfg(test)]
/// The last request head the server received.
fn last_head() -> String {
    LAST.with(|last| {
        let last = last.borrow();
        String::from_utf8(last.0[..last.1].to_vec()).unwrap()
    })
}

#[cfg(test)]
/// A store whose server keeps every request head here, and checks every
/// signature; `enforce`: and checks CRC-64/NVME checksums.
fn headers_world(seed: u64, enforce: bool) -> World {
    let mut w = world_with(seed, Faults::default(), 1, enforce);
    w.server.verify_requests(keep_and_verify);
    w
}

#[cfg(test)]
/// `pairs` as options, each by name.
fn options(pairs: &[(&str, &str)]) -> Options {
    pairs.iter().fold(Options::new(), |o, (name, value)| {
        o.header(name, value)
            .unwrap_or_else(|| panic!("{name} refused"))
    })
}

#[cfg(test)]
/// The values of the lines of header `name` in a request head.
fn values<'a>(head: &'a str, name: &str) -> Vec<&'a str> {
    head.split("\r\n")
        .skip(1)
        .filter_map(|line| line.split_once(": "))
        .filter(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
        .collect()
}

#[cfg(test)]
/// The names the Authorization header says are signed.
fn signed_names(head: &str) -> Vec<String> {
    let auth = values(head, "authorization")[0];
    let names = auth.split("SignedHeaders=").nth(1).unwrap();
    let names = names.split(',').next().unwrap();
    names.split(';').map(str::to_owned).collect()
}

#[cfg(test)]
/// Each of `pairs` arrived once, as given, and is signed.
fn arrived_signed(head: &str, pairs: &[(&str, &str)]) {
    let signed = signed_names(head);
    for (name, value) in pairs {
        assert_eq!(values(head, name), [*value], "{name} in {head}");
        assert!(
            signed.contains(&name.to_ascii_lowercase()),
            "{name} unsigned"
        );
    }
}

#[cfg(test)]
fn report(w: &mut World) -> Report {
    let done = w.last();
    let Outcome::Report(report) = done.outcome() else {
        panic!("not a report: {done:?}")
    };
    report
}

/// Every header a client may write an object with.
const WRITE: &[(&str, &str)] = &[
    ("content-type", "text/plain; charset=utf-8"),
    ("content-encoding", "gzip"),
    ("content-language", "en-GB"),
    ("content-disposition", "attachment; filename=\"a b.txt\""),
    ("cache-control", "max-age=60"),
    ("expires", "Thu, 01 Dec 2033 16:00:00 GMT"),
    ("content-md5", "1B2M2Y8AsgTpgAmY7PhCfg=="),
    ("x-amz-meta-owner", "team a"),
    ("x-amz-meta-note", "caf\u{e9} cr\u{e8}me"),
    ("x-amz-tagging", "a=1&b=2"),
    ("x-amz-storage-class", "STANDARD_IA"),
    ("x-amz-acl", "private"),
    ("x-amz-grant-read", "id=\"abc\""),
    ("x-amz-grant-full-control", "id=\"def\""),
    ("x-amz-server-side-encryption", "aws:kms"),
    (
        "x-amz-server-side-encryption-aws-kms-key-id",
        "arn:aws:kms:k",
    ),
    ("x-amz-server-side-encryption-context", "e30="),
    ("x-amz-server-side-encryption-bucket-key-enabled", "true"),
    ("x-amz-server-side-encryption-customer-algorithm", "AES256"),
    (
        "x-amz-server-side-encryption-customer-key",
        "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
    ),
    (
        "x-amz-server-side-encryption-customer-key-md5",
        "zZ5FnqcIqUjVwvWmyog4zw==",
    ),
    ("x-amz-sdk-checksum-algorithm", "CRC32"),
    ("x-amz-checksum-crc32", "AAAAAA=="),
    ("x-amz-website-redirect-location", "/elsewhere"),
    ("x-amz-object-lock-mode", "GOVERNANCE"),
    (
        "x-amz-object-lock-retain-until-date",
        "2033-01-01T00:00:00Z",
    ),
    ("x-amz-object-lock-legal-hold", "OFF"),
    ("x-amz-request-payer", "requester"),
    ("x-amz-expected-bucket-owner", "111122223333"),
    ("if-none-match", "*"),
];

#[test]
fn every_header_of_a_write_is_sent_as_given_and_signed() {
    let mut w = headers_world(1, false);
    w.fill_tx(LEN, 1);
    let headers = options(WRITE);
    // Asked to encrypt and checksum itself: the client's headers say otherwise.
    let put = Put::default()
        .with_encryption(Some(longshore_s3::report::Encryption::Aes256))
        .with_checksum(Checksum::Compute);
    sealed(|| {
        w.s3.put_with(&mut w.io, 1, "headers/a", TX, LEN, &put, &headers, ONCE)
    })
    .unwrap();
    let report = report(&mut w);
    let End::Answered(answer) = report.end() else {
        panic!("{report:?}")
    };
    assert_eq!(answer.status(), 200, "the signature was accepted");
    let head = last_head();
    arrived_signed(&head, WRITE);
    // The client's checksum and encryption, and nothing of the store's own.
    assert!(
        values(&head, "x-amz-checksum-crc64nvme").is_empty(),
        "{head}"
    );
    assert_eq!(values(&head, "x-amz-server-side-encryption"), ["aws:kms"]);
    let signed = report.request().unwrap();
    assert!(signed.signed_headers_complete());
    assert_eq!(
        core::str::from_utf8(signed.signed_headers().as_bytes()).unwrap(),
        signed_names(&head).join(";")
    );
    assert_eq!(
        w.server.object("/headers/a"),
        Some(&w.io.buf(TX)[..LEN as usize])
    );
}

/// A client's CRC-64/NVME is the one the store checks: the right one is
/// accepted, and a wrong one refused, which a computed one sent beside it
/// or instead of it would not be.
#[test]
fn a_client_checksum_replaces_the_computed_one() {
    let mut w = headers_world(2, true);
    w.fill_tx(LEN, 2);
    let crc = longshore_crc::crc64_nvme(&w.io.buf(TX)[..LEN as usize]);
    let right = longshore_crc::crc64_header_value(crc);
    let right = core::str::from_utf8(&right).unwrap().to_owned();
    let put = Put::default();
    for (key, value, status) in [("ok", right.as_str(), 200), ("bad", "AAAAAAAAAAA=", 400)] {
        let headers = options(&[("x-amz-checksum-crc64nvme", value)]);
        sealed(|| {
            w.s3.put_with(&mut w.io, 1, key, TX, LEN, &put, &headers, ONCE)
        })
        .unwrap();
        let report = report(&mut w);
        let End::Answered(answer) = report.end() else {
            panic!("{report:?}")
        };
        assert_eq!(answer.status(), status, "{key}");
        let head = last_head();
        assert_eq!(values(&head, "x-amz-checksum-crc64nvme"), [value], "{head}");
    }
    assert!(w.server.object("/ok").is_some() && w.server.object("/bad").is_none());
}

#[test]
fn a_write_may_be_conditional_on_the_object_it_replaces() {
    let mut w = headers_world(3, false);
    w.fill_tx(LEN, 3);
    let pairs = [("if-match", "\"some-tag\""), ("x-amz-meta-v", "2")];
    let headers = options(&pairs);
    sealed(|| {
        w.s3.put_with(&mut w.io, 1, "c", TX, LEN, &Put::default(), &headers, ONCE)
    })
    .unwrap();
    let _: Report = report(&mut w);
    arrived_signed(&last_head(), &pairs);
}

/// A read carries a customer's key and its own conditions; an `If-Match`
/// among them replaces the one the expected object would send.
#[test]
fn a_read_carries_the_clients_key_and_conditions() {
    let mut w = headers_world(4, false);
    w.fill_tx(LEN, 4);
    w.s3.put(&mut w.io, 1, "r", TX, LEN, &Put::default(), ONCE)
        .unwrap();
    let _: Report = report(&mut w);
    let pairs = [
        ("x-amz-server-side-encryption-customer-algorithm", "AES256"),
        ("if-match", "\"client\""),
        ("if-modified-since", "Wed, 21 Oct 2015 07:28:00 GMT"),
        ("x-amz-checksum-mode", "ENABLED"),
    ];
    let headers = options(&pairs);
    let tag = longshore_s3::report::ETag::new(b"\"expected\"");
    let expect = longshore_s3::report::Expect::default().with_etag(tag);
    sealed(|| w.s3.head_with(&mut w.io, 2, "r", &expect, &headers, ONCE)).unwrap();
    let _: Report = report(&mut w);
    arrived_signed(&last_head(), &pairs);
    sealed(|| {
        w.s3.get_with(&mut w.io, 3, "r", None, &expect, RX, &headers, ONCE)
    })
    .unwrap();
    let _: Report = report(&mut w);
    arrived_signed(&last_head(), &pairs);
}

#[test]
fn a_copy_carries_its_directives_and_conditions() {
    let mut w = headers_world(5, false);
    w.fill_tx(LEN, 5);
    w.s3.put(&mut w.io, 1, "from", TX, LEN, &Put::default(), ONCE)
        .unwrap();
    let _: Report = report(&mut w);
    let pairs = [
        ("x-amz-metadata-directive", "REPLACE"),
        ("x-amz-tagging-directive", "COPY"),
        ("x-amz-copy-source-if-none-match", "\"other\""),
        (
            "x-amz-copy-source-if-modified-since",
            "Wed, 21 Oct 2015 07:28:00 GMT",
        ),
        (
            "x-amz-copy-source-if-unmodified-since",
            "Wed, 21 Oct 2033 07:28:00 GMT",
        ),
        (
            "x-amz-copy-source-server-side-encryption-customer-algorithm",
            "AES256",
        ),
        ("content-type", "c/d"),
        ("x-amz-meta-copied", "yes"),
    ];
    let headers = options(&pairs);
    sealed(|| w.s3.copy_with(&mut w.io, 2, "from", "to", &headers)).unwrap();
    assert_eq!(w.last().outcome(), Outcome::Copied);
    let head = last_head();
    arrived_signed(&head, &pairs);
    assert_eq!(values(&head, "x-amz-copy-source"), ["/bucket/from"]);
}

/// An upload's beginning, parts and completion each carry the client's
/// headers. Its checksum choice replaces the store's own pair; a part's
/// own checksum replaces the computed one, and the part reports none.
#[test]
fn an_upload_carries_the_clients_headers_at_every_step() {
    let mut w = headers_world(6, false);
    let begin = [("x-amz-checksum-algorithm", "CRC32"), ("x-amz-meta-m", "1")];
    let begin_headers = options(&begin);
    sealed(|| {
        w.s3.multipart_begin_with(&mut w.io, 1, "up", true, &begin_headers)
    })
    .unwrap();
    let Outcome::Begun { upload } = w.last().outcome() else {
        panic!("not begun")
    };
    let begun = last_head();
    arrived_signed(&begun, &begin);
    assert!(values(&begun, "x-amz-checksum-type").is_empty(), "{begun}");

    let part = [
        ("content-md5", "1B2M2Y8AsgTpgAmY7PhCfg=="),
        ("x-amz-checksum-crc32", "AAAAAA=="),
        // An SSE-C header alone S3 refuses: one it takes alone instead.
        ("x-amz-request-payer", "requester"),
    ];
    let part_headers = options(&part);
    w.fill_tx(LEN, 6);
    sealed(|| {
        w.s3.multipart_store_part_with(
            &mut w.io,
            2,
            "up",
            &upload,
            1,
            TX,
            LEN,
            Checksum::Compute,
            &part_headers,
        )
    })
    .unwrap();
    let Outcome::PartStored { tag, checksum } = w.last().outcome() else {
        panic!("no part")
    };
    assert_eq!(checksum, None, "the client's checksum, not ours");
    let stored = last_head();
    arrived_signed(&stored, &part);
    assert!(
        values(&stored, "x-amz-checksum-crc64nvme").is_empty(),
        "{stored}"
    );

    let parts = [longshore_s3::multipart::Part::new(1, tag, None)];
    let len = longshore_s3::multipart::write_manifest(w.io.buf(TX), &parts).unwrap() as u32;
    let complete = [
        ("if-none-match", "*"),
        ("x-amz-request-payer", "requester"),
        ("x-amz-expected-bucket-owner", "111122223333"),
    ];
    let complete_headers = options(&complete);
    sealed(|| {
        let headers = &complete_headers;
        w.s3.multipart_complete_with(&mut w.io, 3, "up", &upload, TX, len, None, headers)
    })
    .unwrap();
    assert_eq!(w.last().outcome(), Outcome::Stored);
    arrived_signed(&last_head(), &complete);
}

/// As many headers as options hold, each signed; the report keeps as many
/// of their names as it has room for and says it did not keep them all.
#[test]
fn the_most_headers_options_hold_are_all_signed() {
    let mut w = headers_world(7, false);
    w.fill_tx(LEN, 7);
    let names: Vec<String> = (0..longshore_s3::options::OPTIONS_MAX)
        .map(|k| format!("x-amz-a-rather-long-name-for-a-header-{k:02}"))
        .collect();
    let pairs: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "v")).collect();
    let headers = options(&pairs);
    assert!(headers.header("x-amz-meta-one-more", "v").is_none());
    sealed(|| {
        w.s3.put_with(
            &mut w.io,
            1,
            "many",
            TX,
            LEN,
            &Put::default(),
            &headers,
            ONCE,
        )
    })
    .unwrap();
    let report = report(&mut w);
    let End::Answered(answer) = report.end() else {
        panic!("{report:?}")
    };
    assert_eq!(answer.status(), 200);
    let head = last_head();
    arrived_signed(&head, &pairs);
    let signed = report.request().unwrap();
    assert!(!signed.signed_headers_complete());
    let listed = signed.signed_headers();
    let kept = core::str::from_utf8(listed.as_bytes()).unwrap();
    assert!(signed_names(&head).join(";").starts_with(kept));
    assert!(!kept.ends_with(';'));
}

#[cfg(test)]
/// Base64-encoded RFC 1321 MD5 digest of `body`, for `Content-MD5` headers.
fn content_md5(body: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut padded = body.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&((body.len() as u64) * 8).to_le_bytes());
    let mut state = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for chunk in padded.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (slot, word) in m.iter_mut().zip(chunk.as_chunks::<4>().0) {
            *slot = u32::from_le_bytes(*word);
        }
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let next = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            (a, b, c, d) = (d, next, b, c);
        }
        state = [
            state[0].wrapping_add(a),
            state[1].wrapping_add(b),
            state[2].wrapping_add(c),
            state[3].wrapping_add(d),
        ];
    }
    let mut raw = [0u8; 16];
    for (dst, word) in raw.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *dst = word.to_le_bytes();
    }
    let mut b64 = [0u8; 24];
    let n = longshore_crc::base64(&raw, &mut b64);
    String::from_utf8(b64[..n].to_vec()).unwrap()
}

/// A batch erase with `Content-MD5` signs and sends the caller's headers
/// without adding a second `x-amz-checksum-crc64nvme` header.
#[test]
fn erase_many_with_content_md5_replaces_computed_crc() {
    assert_eq!(content_md5(b""), "1B2M2Y8AsgTpgAmY7PhCfg==");
    assert_eq!(content_md5(b"abc"), "kAFQmDzST7DWlj99KOF/cg==");
    let mut w = headers_world(8, false);
    let len = longshore_s3::erase::write_manifest(w.io.buf(TX), &["gone"]).unwrap() as u32;
    let md5 = content_md5(&w.io.buf(TX)[..len as usize]);
    assert_ne!(md5, "1B2M2Y8AsgTpgAmY7PhCfg==");
    let sent = [
        ("content-md5", md5.as_str()),
        ("x-amz-bypass-governance-retention", "true"),
    ];
    let headers = options(&sent);
    sealed(|| w.s3.erase_many_with(&mut w.io, 1, TX, len, RX, &headers)).unwrap();
    assert!(matches!(w.last().outcome(), Outcome::ErasedMany { .. }));
    let head = last_head();
    arrived_signed(&head, &sent);
    assert!(
        values(&head, "x-amz-checksum-crc64nvme").is_empty(),
        "{head}"
    );
}

/// A write carrying `Content-MD5` sends it beside the computed CRC.
#[test]
fn put_with_content_md5_keeps_the_computed_crc() {
    let mut w = headers_world(9, false);
    w.fill_tx(LEN, 9);
    let body = w.io.buf(TX)[..LEN as usize].to_vec();
    let md5 = content_md5(&body);
    assert_ne!(md5, "1B2M2Y8AsgTpgAmY7PhCfg==");
    let crc = longshore_crc::crc64_header_value(longshore_crc::crc64_nvme(&body));
    let crc = core::str::from_utf8(&crc).unwrap();
    let headers = options(&[("content-md5", md5.as_str())]);
    let put = Put::default().with_checksum(Checksum::Compute);
    sealed(|| {
        w.s3.put_with(&mut w.io, 1, "md5-only", TX, LEN, &put, &headers, ONCE)
    })
    .unwrap();
    let report = report(&mut w);
    let End::Answered(answer) = report.end() else {
        panic!("{report:?}")
    };
    assert_eq!(answer.status(), 200);
    arrived_signed(
        &last_head(),
        &[
            ("content-md5", md5.as_str()),
            ("x-amz-checksum-crc64nvme", crc),
        ],
    );
}

/// A store that may not replace an object, sent with `Content-MD5`, whose
/// answer is lost: the store's copy is compared by its CRC, and is ours.
#[test]
fn a_no_clobber_store_with_content_md5_whose_answer_is_lost_is_confirmed() {
    let mut w = world_with(11, Faults::default(), 3, true);
    w.server.verify_requests(keep_and_verify);
    w.fill_tx(LEN, 11);
    let md5 = content_md5(&w.io.buf(TX)[..LEN as usize]);
    let headers = options(&[("content-md5", md5.as_str())]);
    w.server.script(Behavior::ApplyThenClose);
    sealed(|| {
        w.s3.store_no_clobber_with(
            &mut w.io,
            1,
            "md5-lost",
            TX,
            LEN,
            Checksum::Compute,
            &headers,
        )
    })
    .unwrap();
    let d = w.last();
    assert_eq!(d.outcome(), Outcome::Stored, "{d:?}");
    assert_eq!(w.s3.store_comparisons(), 1);
}

/// A part sent with `Content-MD5` still reports the checksum computed for
/// it, which its upload's manifest needs.
#[test]
fn a_part_with_content_md5_reports_its_computed_checksum() {
    let mut w = headers_world(12, false);
    w.s3.multipart_begin(&mut w.io, 1, "up-md5", true).unwrap();
    let Outcome::Begun { upload } = w.last().outcome() else {
        panic!("not begun")
    };
    w.fill_tx(LEN, 12);
    let body = w.io.buf(TX)[..LEN as usize].to_vec();
    let md5 = content_md5(&body);
    let headers = options(&[("content-md5", md5.as_str())]);
    sealed(|| {
        w.s3.multipart_store_part_with(
            &mut w.io,
            2,
            "up-md5",
            &upload,
            1,
            TX,
            LEN,
            Checksum::Compute,
            &headers,
        )
    })
    .unwrap();
    let d = w.last();
    let Outcome::PartStored { checksum, .. } = d.outcome() else {
        panic!("no part: {d:?}")
    };
    assert_eq!(checksum, Some(longshore_crc::crc64_nvme(&body)));
}

/// A batch erase sent with `Content-MD5` that the store refuses as damaged
/// on the way is sent again, as one without it is; still without a CRC
/// header of its own.
#[test]
fn a_batch_erase_with_content_md5_refused_as_damaged_is_sent_again() {
    let mut w = world_with(13, Faults::default(), 3, false);
    w.server.verify_requests(keep_and_verify);
    let len = longshore_s3::erase::write_manifest(w.io.buf(TX), &["gone"]).unwrap() as u32;
    let md5 = content_md5(&w.io.buf(TX)[..len as usize]);
    let headers = options(&[("content-md5", md5.as_str())]);
    w.server.script(Behavior::ErrorDocument(400, "BadDigest"));
    sealed(|| w.s3.erase_many_with(&mut w.io, 1, TX, len, RX, &headers)).unwrap();
    let d = w.last();
    assert!(matches!(d.outcome(), Outcome::ErasedMany { .. }), "{d:?}");
    assert_eq!(d.attempts(), 2);
    let head = last_head();
    assert!(
        values(&head, "x-amz-checksum-crc64nvme").is_empty(),
        "{head}"
    );
}

#[cfg(test)]
fn start_multipart_upload(
    w: &mut World,
    token: u64,
    key: &str,
    pattern: u8,
) -> (longshore_s3::multipart::UploadId, u32, u64, String) {
    w.s3.multipart_begin(&mut w.io, token, key, true).unwrap();
    let Outcome::Begun { upload } = w.last().outcome() else {
        panic!("not begun")
    };
    w.fill_tx(LEN, pattern);
    let object = w.io.buf(TX)[..LEN as usize].to_vec();
    let crc = longshore_crc::crc64_nvme(&object);
    w.s3.multipart_store_part(
        &mut w.io,
        token + 1,
        key,
        &upload,
        1,
        TX,
        LEN,
        Checksum::Compute,
    )
    .unwrap();
    let Outcome::PartStored { tag, checksum } = w.last().outcome() else {
        panic!("no part")
    };
    let parts = [longshore_s3::multipart::Part::new(
        1,
        tag,
        checksum.map(longshore_crc::crc64_header_value),
    )];
    let len = longshore_s3::multipart::write_manifest(w.io.buf(TX), &parts).unwrap() as u32;
    let md5 = content_md5(&w.io.buf(TX)[..len as usize]);
    (upload, len, crc, md5)
}

/// `Content-MD5` on multipart completion covers the XML manifest, so the
/// caller's whole-object `object_checksum` is still sent, signed, and used
/// to confirm a completion whose response was lost.
#[test]
fn multipart_complete_with_content_md5_preserves_object_checksum() {
    let mut w = world_with(10, Faults::default(), 4, true);
    w.server.verify_requests(keep_and_verify);

    let (upload, len, crc, md5) = start_multipart_upload(&mut w, 1, "mp-md5", 10);
    let crc_header = longshore_crc::crc64_header_value(crc);
    let crc_text = core::str::from_utf8(&crc_header).unwrap();
    let headers = options(&[("content-md5", md5.as_str())]);
    sealed(|| {
        w.s3.multipart_complete_with(
            &mut w.io,
            3,
            "mp-md5",
            &upload,
            TX,
            len,
            Some(crc),
            &headers,
        )
    })
    .unwrap();
    assert_eq!(w.last().outcome(), Outcome::Stored);
    arrived_signed(
        &last_head(),
        &[
            ("content-md5", md5.as_str()),
            ("x-amz-checksum-crc64nvme", crc_text),
        ],
    );

    let (upload2, len2, crc2, md5_2) = start_multipart_upload(&mut w, 10, "mp-lost", 11);
    let headers2 = options(&[("content-md5", md5_2.as_str())]);
    w.server.script(Behavior::ApplyThenClose);
    sealed(|| {
        w.s3.multipart_complete_with(
            &mut w.io,
            12,
            "mp-lost",
            &upload2,
            TX,
            len2,
            Some(crc2),
            &headers2,
        )
    })
    .unwrap();
    assert_eq!(w.last(), Done::new(12, Outcome::Stored, 3));
    assert_eq!(w.s3.store_comparisons(), 1);

    // An explicit x-amz-checksum-* header still replaces `object_checksum`.
    let (upload3, len3, crc3, _) = start_multipart_upload(&mut w, 20, "mp-override", 12);
    let crc3_header = longshore_crc::crc64_header_value(crc3);
    let crc3_text = core::str::from_utf8(&crc3_header).unwrap();
    let override_headers = options(&[("x-amz-checksum-crc64nvme", crc3_text)]);
    sealed(|| {
        w.s3.multipart_complete_with(
            &mut w.io,
            22,
            "mp-override",
            &upload3,
            TX,
            len3,
            Some(crc3 ^ 1),
            &override_headers,
        )
    })
    .unwrap();
    assert_eq!(w.last().outcome(), Outcome::Stored);
    assert_eq!(
        values(&last_head(), "x-amz-checksum-crc64nvme"),
        [crc3_text]
    );
}
