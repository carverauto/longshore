// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::*;
use longshore_common::io::Limits;
use longshore_http_client::head::parse_request;
use longshore_s3::sigv4::{authorization, Request, Scope, UNSIGNED_PAYLOAD};
use longshore_s3::time::amz_date;

pub(super) const REGION: &str = "us-test-1";
pub(super) const NOW: u64 = 1_800_000_000;
pub(super) const READER: (&str, &str) =
    ("AKIDREADER", "secret-of-the-reader/0123456789+abcdefghij");
pub(super) const WRITER: (&str, &str) =
    ("AKIDWRITER", "secret-of-the-writer/0123456789+abcdefghij");

pub(super) const FILE: &str = "\
# the cache's keys
AKIDREADER secret-of-the-reader/0123456789+abcdefghij 0:r: 1:r:tables/

\tAKIDWRITER\tsecret-of-the-writer/0123456789+abcdefghij 0:rw:ingest/ 0:-:ingest/private/ 0:r:\r
";

/// A head signed by `key` at `secs`, as an SDK sends it.
pub(super) fn signed(key: (&str, &str), method: &str, target: &str, secs: u64) -> Vec<u8> {
    let date = amz_date(secs);
    let date_text = core::str::from_utf8(&date).unwrap();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let pairs: Vec<(&str, &str)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| p.split_once('=').unwrap_or((p, "")))
        .collect();
    let headers = [
        ("host", "cache.test"),
        ("x-amz-date", date_text),
        ("x-amz-content-sha256", UNSIGNED_PAYLOAD),
    ];
    let req = Request::new(method, path, &pairs, &headers, UNSIGNED_PAYLOAD);
    let scope = Scope::new(key.0, key.1, REGION, "s3", &date);
    let mut out = [0u8; 1024];
    let n = authorization(&req, &scope, &mut out).unwrap();
    let auth = core::str::from_utf8(&out[..n]).unwrap();
    format!(
        "{method} {target} HTTP/1.1\r\nHost: cache.test\r\nx-amz-date: {date_text}\r\n\
         x-amz-content-sha256: {UNSIGNED_PAYLOAD}\r\nAuthorization: {auth}\r\n\r\n"
    )
    .into_bytes()
}

/// Verify a head as `keys` does.
pub(super) fn check(keys: &Keys, buf: &[u8], now: u64) -> Result<Signer, Refusal> {
    let head = parse_request(buf, 8192).unwrap().unwrap();
    keys.verify(&head, buf, now)
}

pub(super) fn keys(sizes: KeysSizes) -> Keys {
    let (limits, config) = KeysConfig::plan(Limits::BASE, sizes).unwrap();
    Keys::new(config, &limits, REGION, FileId::new(0))
}

fn loaded() -> Keys {
    let mut k = keys(KeysSizes::new(4, 4));
    k.load(FILE.as_bytes()).unwrap();
    k
}

#[test]
fn a_key_of_the_table_is_verified_and_allowed_its_grants() {
    let k = loaded();
    assert_eq!((k.len(), k.audit()), (2, Ok(())));
    let reader = check(&k, &signed(READER, "GET", "/b/a", NOW), NOW).unwrap();
    assert!(k.allows(reader, 0, b"any/key", false));
    assert!(!k.allows(reader, 0, b"any/key", true));
    assert!(k.allows(reader, 1, b"tables/t1", false));
    assert!(
        !k.allows(reader, 1, b"other/t1", false),
        "outside its prefixes"
    );
    assert!(!k.allows(reader, 2, b"", false), "no grant in that origin");

    let writer = check(&k, &signed(WRITER, "PUT", "/b/ingest/x", NOW), NOW).unwrap();
    assert_ne!(writer, reader);
    assert!(k.allows(writer, 0, b"ingest/x", true));
    assert!(k.allows(writer, 0, b"ingest/", false));
    assert!(
        !k.allows(writer, 0, b"ingest", true),
        "not under the prefix"
    );
    assert!(
        k.allows(writer, 0, b"ingest", false),
        "under the empty prefix"
    );
    // The longest prefix decides, and `-` takes back what a shorter gave.
    assert!(!k.allows(writer, 0, b"ingest/private/x", true));
    assert!(!k.allows(writer, 0, b"ingest/private/x", false));
    assert!(k.allows(writer, 0, b"ingest/privatex", true));
}

#[test]
fn every_refusal_is_denied_or_not_served() {
    let k = loaded();
    let stranger = ("AKIDSTRANGER", READER.1);
    let wrong = (READER.0, WRITER.1);
    for (buf, now) in [
        (signed(stranger, "GET", "/b/k", NOW), NOW),
        (signed(wrong, "GET", "/b/k", NOW), NOW),
        (signed(READER, "GET", "/b/k", NOW), NOW + 20 * 60),
        (signed(READER, "GET", "/b/k", NOW), NOW - 20 * 60),
        (
            b"GET /b/k HTTP/1.1\r\nHost: cache.test\r\n\r\n".to_vec(),
            NOW,
        ),
    ] {
        assert_eq!(
            check(&k, &buf, now),
            Err(Refusal::Denied),
            "{}",
            String::from_utf8_lossy(&buf)
        );
    }
    let presigned = b"GET /b/k?X-Amz-Signature=00 HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    assert_eq!(check(&k, presigned, NOW), Err(Refusal::NotServed));
    assert_eq!(
        (Refusal::Denied.status(), Refusal::NotServed.status()),
        (403, 501)
    );
    // A secret signing under an unknown key is the decoy's: still refused.
    let decoy = ("AKIDSTRANGER", DECOY);
    assert_eq!(
        check(&k, &signed(decoy, "GET", "/b/k", NOW), NOW),
        Err(Refusal::Denied)
    );
    // A table with no key refuses everything.
    let empty = keys(KeysSizes::new(1, 1));
    assert!(empty.is_empty());
    assert_eq!(
        check(&empty, &signed(READER, "GET", "/b/k", NOW), NOW),
        Err(Refusal::Denied)
    );
}

#[test]
fn a_file_that_does_not_parse_keeps_the_table() {
    let mut k = loaded();
    let reader = check(&k, &signed(READER, "GET", "/b/k", NOW), NOW).unwrap();
    let bad = "AKIDREADER secret 0:r:\nAKIDNEW\n";
    assert_eq!(
        k.load(bad.as_bytes()),
        Err(KeyFileError::new(2, KeyFault::Line))
    );
    assert_eq!(k.check_same(reader), (2, true));
    // The same file again changes nothing, and a signer stays good.
    k.load(FILE.as_bytes()).unwrap();
    assert_eq!((k.counts().changes(), k.check_same(reader)), (1, (2, true)));
    // A file without the writer: the writer is refused, and signers of the
    // table replaced allow nothing more.
    let only_reader = FILE.lines().take(2).collect::<Vec<_>>().join("\n");
    k.load(only_reader.as_bytes()).unwrap();
    assert_eq!((k.len(), k.counts().changes()), (1, 2));
    assert!(!k.allows(reader, 0, b"k", false));
    assert_eq!(
        check(&k, &signed(WRITER, "GET", "/b/k", NOW), NOW),
        Err(Refusal::Denied)
    );
    let again = check(&k, &signed(READER, "GET", "/b/k", NOW), NOW).unwrap();
    assert!(k.allows(again, 0, b"k", false));
    assert_eq!(k.audit(), Ok(()));
}

impl Keys {
    /// Keys in use, and whether `signer` still allows a read of the whole
    /// of origin 0.
    fn check_same(&self, signer: Signer) -> (usize, bool) {
        (self.len(), self.allows(signer, 0, b"k", false))
    }
}

#[test]
fn a_plan_is_bounded() {
    let plan = |s: KeysSizes| KeysConfig::plan(Limits::BASE, s).map(|(_, c)| c.read_len());
    assert_eq!(plan(KeysSizes::new(1, 1)), Ok(64 * 1024));
    assert_eq!(plan(KeysSizes::new(0, 1)), Err(KeysPlanError::Zero));
    assert_eq!(plan(KeysSizes::new(1, 0)), Err(KeysPlanError::Zero));
    let length = [
        KeysSizes::new(1, 1).with_id_max(0),
        KeysSizes::new(1, 1).with_id_max(129),
        KeysSizes::new(1, 1).with_secret_max(129),
        KeysSizes::new(1, 1).with_prefix_max(65_536),
        KeysSizes::new(1, 1).with_file_max(0),
    ];
    for s in length {
        assert_eq!(plan(s), Err(KeysPlanError::Length), "{s:?}");
    }
    let last = KeysSizes::new(1, 1).with_token_base(u64::MAX);
    assert_eq!(plan(last), Err(KeysPlanError::Overflow));
    // Buffers that have a size keep it, and bound the read.
    let sized = Limits::BASE.with_buffers(2).with_buffer_size(4096);
    let (limits, config) = KeysConfig::plan(sized, KeysSizes::new(1, 1)).unwrap();
    assert_eq!(
        (limits.buffers(), limits.buffer_size(), config.read_len()),
        (3, 4096, 4096)
    );
    assert_eq!(limits.ops_max(), Limits::BASE.ops_max() + 1);
    let k = Keys::new(config, &limits, REGION, FileId::new(0));
    assert_eq!(k.buf, BufId::new(2));
}
