// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Operations that work on objects without moving their bytes through the
//! caller: stat, optional headers, copy, batch erase, delimiter listing and
//! presigned URLs. Against the in-tree HTTP server on one simulated `Io`,
//! with heap allocation forbidden while operations run.

#[cfg(test)]
mod common;
use common::*;
use longshore_s3::erase::{write_manifest, Failures};
use longshore_s3::options::Options;
use longshore_s3::presign::{self, Access, PresignError};
use longshore_s3::stat::header_in;

const LEN: u32 = 5000;

#[cfg(test)]
fn described() -> Options {
    Options::new()
        .content_type("text/plain")
        .and_then(|o| o.metadata("Owner", "team a"))
        .and_then(|o| o.storage_class("STANDARD_IA"))
        .unwrap()
}

#[cfg(test)]
impl World {
    fn stat(&mut self, token: u64, key: &str, into: Option<BufId>) -> Outcome {
        self.s3.stat(&mut self.io, token, key, into).unwrap();
        self.last().outcome()
    }

    fn put(&mut self, token: u64, key: &str, pattern: u8) {
        self.fill_tx(LEN, pattern);
        self.s3
            .store(&mut self.io, token, key, TX, LEN, Checksum::Compute)
            .unwrap();
        assert_eq!(self.last().outcome(), Outcome::Stored);
    }
}

#[test]
fn stat_reports_an_object_without_fetching_it() {
    let mut w = world_with(1, Faults::default(), 3, true);
    w.fill_tx(LEN, 3);
    let crc = longshore_crc::crc64_nvme(&w.io.buf(TX)[..LEN as usize]);
    w.s3.store_with(
        &mut w.io,
        1,
        "doc",
        TX,
        LEN,
        Checksum::Compute,
        &described(),
    )
    .unwrap();
    assert_eq!(w.last().outcome(), Outcome::Stored);

    w.io.buf(RX).fill(0);
    let Outcome::Stat(stat) = w.stat(2, "doc", Some(RX)) else {
        panic!("expected a stat")
    };
    assert_eq!(stat.size(), u64::from(LEN));
    assert_eq!(stat.modified(), Some(1_445_412_480));
    assert_eq!(
        stat.checksum(),
        Some(longshore_crc::crc64_header_value(crc))
    );
    assert!(stat.tag().is_some_and(|t| t.as_bytes().starts_with(b"\"")));
    // No body was received: the buffer holds the head and nothing after it.
    let head = &w.io.buf(RX)[..stat.head_len() as usize];
    assert!(head.starts_with(b"HTTP/1.1 200") && head.ends_with(b"\r\n\r\n"));
    assert_eq!(header_in(head, "content-type"), Some(&b"text/plain"[..]));
    assert_eq!(header_in(head, "x-amz-meta-owner"), Some(&b"team a"[..]));
    assert_eq!(
        header_in(head, "x-amz-storage-class"),
        Some(&b"STANDARD_IA"[..])
    );
    assert!(w.io.buf(RX)[stat.head_len() as usize..]
        .iter()
        .all(|b| *b == 0));

    // Without a buffer the fields are the same and no head is copied.
    let Outcome::Stat(bare) = w.stat(3, "doc", None) else {
        panic!("no stat")
    };
    assert_eq!(
        (bare.size(), bare.modified(), bare.checksum(), bare.tag()),
        (stat.size(), stat.modified(), stat.checksum(), stat.tag())
    );
    assert_eq!(bare.head_len(), 0);
    assert_eq!(w.stat(4, "absent", None), Outcome::NotFound);
}

#[test]
fn optional_headers_are_sent_again_on_a_retry() {
    let mut w = world(2, Faults::default(), 3);
    w.fill_tx(LEN, 1);
    w.server.script(Behavior::Status(503));
    w.server.script(Behavior::CloseBeforeResponse);
    w.s3.store_no_clobber_with(&mut w.io, 1, "k", TX, LEN, Checksum::None, &described())
        .unwrap();
    let d = w.last();
    assert_eq!((d.outcome(), d.attempts()), (Outcome::Stored, 3));
    let Outcome::Stat(stat) = w.stat(2, "k", Some(RX)) else {
        panic!("expected a stat")
    };
    let head = &w.io.buf(RX)[..stat.head_len() as usize];
    assert_eq!(header_in(head, "x-amz-meta-owner"), Some(&b"team a"[..]));
    // A plain store of the same key afterwards carries none of them.
    w.put(3, "k", 2);
    let Outcome::Stat(plain) = w.stat(4, "k", Some(RX)) else {
        panic!("expected a stat")
    };
    let plain_head = &w.io.buf(RX)[..plain.head_len() as usize];
    assert_eq!(header_in(plain_head, "x-amz-meta-owner"), None);
    assert_eq!(header_in(plain_head, "content-type"), None);
}

#[test]
fn a_copy_is_made_inside_the_store() {
    let mut w = world_with(3, Faults::default(), 3, true);
    w.fill_tx(LEN, 7);
    let sent = w.io.buf(TX)[..LEN as usize].to_vec();
    w.s3.store_with(
        &mut w.io,
        1,
        "a/src",
        TX,
        LEN,
        Checksum::Compute,
        &described(),
    )
    .unwrap();
    assert_eq!(w.last().outcome(), Outcome::Stored);

    w.s3.copy(&mut w.io, 2, "a/src", "b/dst").unwrap();
    let d = w.last();
    assert_eq!((d.outcome(), d.attempts()), (Outcome::Copied, 1));
    w.s3.fetch(&mut w.io, 3, "b/dst", None, RX).unwrap();
    assert_eq!(
        w.last().outcome(),
        Outcome::Fetched {
            len: LEN,
            verified: true
        }
    );
    assert!(w.io.buf(RX)[..LEN as usize] == sent[..]);
    // What describes the object came along.
    let Outcome::Stat(stat) = w.stat(4, "b/dst", Some(RX)) else {
        panic!("expected a stat")
    };
    let head = &w.io.buf(RX)[..stat.head_len() as usize];
    assert_eq!(header_in(head, "content-type"), Some(&b"text/plain"[..]));

    w.s3.copy(&mut w.io, 5, "absent", "c").unwrap();
    assert_eq!(w.last().outcome(), Outcome::NotFound);
    assert_eq!(w.s3.copy(&mut w.io, 6, "", "c"), Err(SubmitError::BadKey));
}

#[test]
fn a_copy_answered_with_an_error_document_is_not_a_copy() {
    let mut w = world(4, Faults::default(), 3);
    w.put(1, "src", 1);
    // Status 200 and a transient error: tried again.
    w.server
        .script(Behavior::ErrorDocument(200, "InternalError"));
    w.s3.copy(&mut w.io, 2, "src", "dst").unwrap();
    let d = w.last();
    assert_eq!((d.outcome(), d.attempts()), (Outcome::Copied, 2));
    assert!(w.server.object("/dst").is_some());
    // Status 200 and an error that will not improve.
    w.server
        .script(Behavior::ErrorDocument(200, "AccessDenied"));
    w.s3.copy(&mut w.io, 3, "src", "other").unwrap();
    let denied = w.last();
    assert_eq!(
        (denied.outcome(), denied.attempts()),
        (Outcome::Fatal(Fatal::ErrorDocument), 1)
    );
    assert!(w.server.object("/other").is_none());
    // The response to a copy is lost: the retry copies again, harmlessly.
    w.server.script(Behavior::ApplyThenClose);
    w.s3.copy(&mut w.io, 4, "src", "third").unwrap();
    let recopied = w.last();
    assert_eq!(
        (recopied.outcome(), recopied.attempts()),
        (Outcome::Copied, 2)
    );
}

/// What a copy's answer said is read from the document whole: the ETag
/// of its result and the code of its error, never markup a comment holds.
#[test]
fn what_a_copy_answer_said_is_read_from_its_document_whole() {
    let mut w = world(4, Faults::default(), 3);
    w.put(1, "src", 1);
    w.s3.copy(&mut w.io, 2, "src", "dst").unwrap();
    assert_eq!(w.last().outcome(), Outcome::Copied);
    // The in-tree server gives every copy this ETag.
    let etag = w.s3.said().etag().expect("the copy's ETag");
    assert_eq!(etag.as_bytes(), b"\"copied\"");
    const ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 89\r\n\r\n\
<CopyObjectResult><!-- <ETag>fake</ETag> --><ETag>&quot;b&quot;</ETag></CopyObjectResult>";
    w.server.script(Behavior::Raw(ANSWER));
    w.s3.copy(&mut w.io, 4, "src", "dst").unwrap();
    assert_eq!(w.last().outcome(), Outcome::Copied);
    let said = w.s3.said();
    assert_eq!(
        said.etag().map(|e| e.as_bytes().to_vec()),
        Some(b"\"b\"".to_vec())
    );
    assert_eq!(said.code(), None);
    w.server
        .script(Behavior::ErrorDocument(200, "AccessDenied"));
    w.s3.copy(&mut w.io, 5, "src", "dst").unwrap();
    assert_eq!(w.last().outcome(), Outcome::Fatal(Fatal::ErrorDocument));
    let denied = w.s3.said();
    assert_eq!(
        denied.code().map(|c| c.as_bytes().to_vec()),
        Some(b"AccessDenied".to_vec())
    );
    assert_eq!(denied.etag(), None);
}

#[test]
fn a_batch_erase_reports_the_keys_it_could_not_erase() {
    let mut w = world_with(5, Faults::default(), 3, true);
    for (token, key) in [(1, "a"), (2, "dir/b&c"), (3, "locked/c")] {
        w.put(token, key, token as u8);
    }
    w.server.deny_erase("locked/");
    let keys = ["a", "dir/b&c", "locked/c", "never-there"];
    let len = write_manifest(w.io.buf(TX), &keys).unwrap() as u32;
    // One failed attempt first: the same document is sent again.
    w.server.script(Behavior::Status(503));
    w.s3.erase_many(&mut w.io, 10, TX, len, RX).unwrap();
    let d = w.last();
    let Outcome::ErasedMany { len: report } = d.outcome() else {
        panic!("expected a batch result, got {d:?}")
    };
    assert_eq!(d.attempts(), 2);
    let failures: Vec<_> = Failures::parse(&w.io.buf(RX)[..report as usize])
        .unwrap()
        .map(|f| f.unwrap())
        .collect();
    let failures: Vec<_> = failures.iter().map(|f| (f.key_raw(), f.code())).collect();
    assert_eq!(failures, [(&b"locked/c"[..], &b"AccessDenied"[..])]);
    assert_eq!(w.stat(11, "a", None), Outcome::NotFound);
    assert_eq!(w.stat(12, "dir/b&c", None), Outcome::NotFound);
    assert!(matches!(w.stat(13, "locked/c", None), Outcome::Stat(_)));
}

#[test]
fn a_delimiter_lists_one_level() {
    let mut w = world(6, Faults::default(), 3);
    for (token, key) in [(1, "a/1"), (2, "a/2"), (3, "b/1"), (4, "top")] {
        w.put(token, key, token as u8);
    }
    let mut list = |prefix: &str, after: Option<&str>, max: u16| {
        w.s3.list_with(&mut w.io, 20, prefix, after, max, Some("/"), RX)
            .unwrap();
        let Outcome::Listed { len } = w.last().outcome() else {
            panic!("listing failed")
        };
        let listing = Listing::parse(&w.io.buf(RX)[..len as usize]).unwrap();
        let keys: Vec<Vec<u8>> = listing
            .entries()
            .map(|e| e.unwrap().key_raw().to_vec())
            .collect();
        let prefixes: Vec<Vec<u8>> = listing
            .common_prefixes()
            .map(|p| p.unwrap().to_vec())
            .collect();
        (keys, prefixes, listing.is_truncated())
    };
    let (mut keys, mut prefixes, mut truncated) = list("", None, 100);
    assert_eq!(keys, [b"top"]);
    assert_eq!(prefixes, [b"a/", b"b/"]);
    assert!(!truncated);

    // Below a prefix the keys themselves are listed.
    (keys, prefixes, _) = list("a/", None, 100);
    assert_eq!(keys, [b"a/1", b"a/2"]);
    assert!(prefixes.is_empty());

    // Paging by the last key, with pages that end on plain keys.
    (keys, prefixes, truncated) = list("a/", None, 1);
    assert_eq!(keys, [b"a/1"]);
    assert!(prefixes.is_empty() && truncated);
    (keys, prefixes, truncated) = list("a/", Some("a/1"), 1);
    assert_eq!(keys, [b"a/2"]);
    assert!(prefixes.is_empty() && !truncated);
    (keys, prefixes, truncated) = list("", Some("b/1"), 1);
    assert_eq!(keys, [b"top"]);
    assert!(prefixes.is_empty() && !truncated);

    // The plain listing is unchanged: every key, no prefixes.
    w.s3.list(&mut w.io, 30, "", None, 100, RX).unwrap();
    let Outcome::Listed { len } = w.last().outcome() else {
        panic!("listing failed")
    };
    let listing = Listing::parse(&w.io.buf(RX)[..len as usize]).unwrap();
    assert_eq!(listing.entries().count(), 4);
    assert_eq!(listing.common_prefixes().count(), 0);
}

#[test]
fn a_presigned_url_names_the_bucket_host_and_the_key() {
    let mut w = world(7, Faults::default(), 3);
    let mut out = [0u8; 1024];
    let n =
        w.s3.presign(&mut w.io, &mut out, Access::Fetch, "dir/a b", 3600)
            .unwrap();
    let url = core::str::from_utf8(&out[..n]).unwrap();
    assert!(url.starts_with("http://bucket.objects.test/dir/a%20b?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIDEXAMPLE%2F"));
    assert!(url.contains("%2Fus-test-1%2Fs3%2Faws4_request&"));
    assert!(url.contains("&X-Amz-Expires=3600&X-Amz-SignedHeaders=host&X-Amz-Signature="));
    assert_eq!(
        w.s3.presign(&mut w.io, &mut out, Access::Store, "k", 0),
        Err(PresignError::BadExpiry)
    );
}

#[test]
fn a_presigned_url_carries_a_port_that_is_not_the_default() {
    let mut w = world(8, Faults::default(), 3);
    let mut cfg = s3_config(3, false);
    cfg = cfg.with_port(9000);
    let s3 = S3::new(cfg);
    let creds =
        Credentials::new("AKIDEXAMPLE", "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY").unwrap();
    let now = w.io.unix_secs();
    let mut out = [0u8; 1024];
    let n = s3
        .presign(&mut w.io, &mut out, Access::Fetch, "dir/a", 600)
        .unwrap();
    let url = core::str::from_utf8(&out[..n]).unwrap();
    assert!(url.starts_with("http://bucket.objects.test:9000/dir/a?"));
    // Signed for the Host header a client sends to that port.
    let mut expected = [0u8; 1024];
    let target = presign::Target::new("http", "bucket.objects.test:9000", "", "us-test-1", &creds);
    let m = presign::presign(&mut expected, &target, Access::Fetch, "dir/a", now, 600).unwrap();
    assert_eq!(url.as_bytes(), &expected[..m]);
}

/// The store refusing the checksum of a batch erase means the document was
/// damaged on the way: it is sent again. The refusal arrives in the
/// caller's buffer, where the report would have.
#[test]
fn a_batch_erase_whose_checksum_is_refused_is_sent_again() {
    let mut w = world_with(9, Faults::default(), 3, true);
    w.put(1, "a", 1);
    let mut len = write_manifest(w.io.buf(TX), &["a"]).unwrap() as u32;
    w.server.script(Behavior::ErrorDocument(400, "BadDigest"));
    w.s3.erase_many(&mut w.io, 10, TX, len, RX).unwrap();
    let d = w.last();
    let Outcome::ErasedMany { len: report } = d.outcome() else {
        panic!("expected a batch result, got {d:?}")
    };
    assert_eq!(d.attempts(), 2);
    assert_eq!(
        Failures::parse(&w.io.buf(RX)[..report as usize])
            .unwrap()
            .count(),
        0
    );
    assert_eq!(w.stat(11, "a", None), Outcome::NotFound);

    // Any other refusal is final.
    w.put(2, "b", 2);
    len = write_manifest(w.io.buf(TX), &["b"]).unwrap() as u32;
    w.server
        .script(Behavior::ErrorDocument(400, "MalformedXML"));
    w.s3.erase_many(&mut w.io, 12, TX, len, RX).unwrap();
    assert_eq!(
        w.last(),
        Done::new(12, Outcome::Fatal(Fatal::Status(400)), 1)
    );
    assert!(matches!(w.stat(13, "b", None), Outcome::Stat(_)));
}

/// A batch erase or listing submitted as the very first operation on a fresh
/// slot uses the store's configured retry budget, and `Options::once` limits
/// a batch erase to one attempt.
#[test]
fn a_fresh_slot_retries_batch_erase_and_listing() {
    let mut w = world_with(10, Faults::default(), 3, true);
    let len = write_manifest(w.io.buf(TX), &["missing"]).unwrap() as u32;
    w.server.script(Behavior::Status(503));
    w.s3.erase_many(&mut w.io, 1, TX, len, RX).unwrap();
    let d = w.last();
    assert!(matches!(d.outcome(), Outcome::ErasedMany { .. }), "{d:?}");
    assert_eq!(d.attempts(), 2);

    // `Options::once` caps retries to a single attempt.
    let once = Options::new().once();
    w.server.script(Behavior::Status(503));
    w.s3.erase_many_with(&mut w.io, 2, TX, len, RX, &once)
        .unwrap();
    assert_eq!(
        w.last(),
        Done::new(2, Outcome::Fatal(Fatal::RetriesExhausted), 1)
    );

    // A fresh store's first listing also uses the configured retry budget.
    let mut list_world = world(11, Faults::default(), 3);
    list_world.server.script(Behavior::Status(503));
    list_world
        .s3
        .list_with(&mut list_world.io, 3, "", None, 10, None, RX)
        .unwrap();
    let listed = list_world.last();
    assert!(
        matches!(listed.outcome(), Outcome::Listed { .. }),
        "{listed:?}"
    );
    assert_eq!(listed.attempts(), 2);
}

#[test]
fn erase_many_with_refuses_forward_only_headers() {
    let mut w = world_with(12, Faults::default(), 1, true);
    let len = write_manifest(w.io.buf(TX), &["a"]).unwrap() as u32;
    for (name, value) in [("range", "bytes=0-1"), ("x-amz-copy-source", "/bucket/key")] {
        let headers = Options::new().forwarded(name, value).unwrap();
        assert_eq!(
            w.s3.erase_many_with(&mut w.io, 1, TX, len, RX, &headers),
            Err(SubmitError::BadRange),
            "{name}"
        );
    }
    assert_eq!(w.s3.in_progress(), 0);
    assert_eq!(w.server.requests(), 0);
}

#[test]
fn a_refused_submission_does_not_leak_its_one_shot_aim() {
    let mut w = world(13, Faults::default(), 1);
    let shard = (
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 250)), 80),
        99,
    );
    let len = write_manifest(w.io.buf(TX), &["a"]).unwrap() as u32;
    let forwarded = Options::new().forwarded("range", "bytes=0-1").unwrap();
    let upload = longshore_s3::multipart::UploadId::new(b"u1").unwrap();
    let expect = longshore_s3::report::Expect::default();
    let once = longshore_s3::report::Limit::new(1, None);
    let empty = Options::new();

    // An armed aim redirects the immediately following submission away from the endpoint.
    w.s3.aim(Some(shard));
    w.s3.erase_many(&mut w.io, 1, TX, len, RX).unwrap();
    assert!(matches!(w.last().outcome(), Outcome::Fatal(_)));
    assert_eq!(w.server.requests(), 0);

    // Refused submissions across typed entry points consume the aim so subsequent
    // batch-delete and listing operations still reach the endpoint.
    w.s3.aim(Some(shard));
    assert_eq!(
        w.s3.fetch(&mut w.io, 2, "k", Some((5, 1)), RX),
        Err(SubmitError::BadRange)
    );
    w.s3.erase_many(&mut w.io, 3, TX, len, RX).unwrap();
    assert!(matches!(w.last().outcome(), Outcome::ErasedMany { .. }));

    w.s3.aim(Some(shard));
    assert_eq!(
        w.s3.store_with(&mut w.io, 4, "k", TX, 0, Checksum::None, &forwarded),
        Err(SubmitError::BadRange)
    );
    w.s3.list(&mut w.io, 5, "", None, 10, RX).unwrap();
    assert!(matches!(w.last().outcome(), Outcome::Listed { .. }));

    w.s3.aim(Some(shard));
    assert_eq!(w.s3.copy(&mut w.io, 6, "", "dst"), Err(SubmitError::BadKey));
    w.s3.list_with(&mut w.io, 7, "", None, 10, Some("/"), RX)
        .unwrap();
    assert!(matches!(w.last().outcome(), Outcome::Listed { .. }));

    w.s3.aim(Some(shard));
    assert_eq!(
        w.s3.erase_many_with(&mut w.io, 8, TX, len, RX, &forwarded),
        Err(SubmitError::BadRange)
    );
    w.s3.list_continue(&mut w.io, 9, "", "tok", 10, None, RX)
        .unwrap();
    assert!(matches!(w.last().outcome(), Outcome::Listed { .. }));

    w.s3.aim(Some(shard));
    let bad_part =
        w.s3.multipart_store_part(&mut w.io, 10, "k", &upload, 0, TX, 0, Checksum::None);
    assert_eq!(bad_part, Err(SubmitError::BadPart));
    w.s3.erase_many(&mut w.io, 11, TX, len, RX).unwrap();
    assert!(matches!(w.last().outcome(), Outcome::ErasedMany { .. }));

    w.s3.aim(Some(shard));
    let bad_get =
        w.s3.get_with(&mut w.io, 12, "k", Some((5, 1)), &expect, RX, &empty, once);
    assert_eq!(bad_get, Err(SubmitError::BadRange));
    w.s3.list(&mut w.io, 13, "", None, 10, RX).unwrap();
    assert!(matches!(w.last().outcome(), Outcome::Listed { .. }));

    w.s3.aim(Some(shard));
    assert_eq!(
        w.s3.list_continue(&mut w.io, 14, "", "", 10, None, RX),
        Err(SubmitError::BadKey)
    );
    w.s3.erase_many(&mut w.io, 15, TX, len, RX).unwrap();
    assert!(matches!(w.last().outcome(), Outcome::ErasedMany { .. }));
}
