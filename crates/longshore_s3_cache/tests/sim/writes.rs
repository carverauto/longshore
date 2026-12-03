// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Writes through the cache to the origin behind it: a PUT kept as the
//! new version and read back as a hit, the origin's refusals passed on
//! with their codes, a write that gets no answer, a PUT too large for one
//! request, a DELETE and a copy, each answer read off the wire and the
//! object at the origin checked.

use crate::front::{body, call, get, split, Front, Plan, BLOCK};
use crate::peer::End;
use longshore_http_client::server::Behavior;

/// What client `i` received, as head and body.
fn answer(f: &mut Front, i: usize) -> (String, Vec<u8>) {
    let got = f.received(i);
    let (head, body) = split(&got);
    (head, body.to_vec())
}

/// Client `i` sends `request` and reads `expect` bytes; the answer.
pub fn exchange(f: &mut Front, i: usize, request: &[u8], expect: usize) -> (String, Vec<u8>) {
    f.start(i, request, expect);
    f.run(20_000);
    assert_eq!(f.peers[i].end, Some(End::Whole), "{:?}", f.peers[i]);
    answer(f, i)
}

/// Client `i` sends `request` and reads what comes until the cache has
/// answered and the backend has had a second to deliver it; the answer.
pub fn ask(f: &mut Front, i: usize, request: &[u8]) -> (String, Vec<u8>) {
    f.start(i, request, 1 << 20);
    f.wait(1_000_000_000);
    answer(f, i)
}

/// The head of the 200 a PUT is answered with, for an ETag the origin
/// gives as eighteen bytes: the origin's lines, the ETag and the id of
/// its request, then the length.
pub const STORED: usize = "HTTP/1.1 200 OK\r\nETag: \"0123456789abcdef\"\r\n\
    x-amz-request-id: sim-request-0000000001\r\nContent-Length: 0\r\n\r\n"
    .len();

/// The ETag in `head`.
pub fn etag_of(head: &str) -> String {
    let line = head
        .lines()
        .find(|l| l.starts_with("ETag: "))
        .expect("an ETag");
    line["ETag: ".len()..].to_string()
}

/// The head of a 200 for an object of `len` bytes at `etag`.
/// The head of a read the cache relayed from the origin: the origin's
/// lines as it gave them, its request id as `masked` writes it, and the
/// body's length.
pub fn origin_head(len: usize, etag: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\
x-amz-request-id: sim-request-??????????\r\nContent-Length: {len}\r\n\r\n"
    )
}

/// `head` with the digits of the request id the in-tree origin names,
/// `sim-request-` and ten of them, as `?`: of the same length, and the
/// same from answer to answer.
pub fn masked(head: &str) -> String {
    const ID: &str = "x-amz-request-id: sim-request-";
    match head.find(ID) {
        Some(at) => {
            let digits = at + ID.len();
            let end = (digits + 10).min(head.len());
            format!(
                "{}{}{}",
                &head[..digits],
                "?".repeat(end - digits),
                &head[end..]
            )
        }
        None => head.to_string(),
    }
}

pub fn ok_head(len: usize, etag: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n"
    )
}

#[test]
fn a_put_is_stored_at_the_origin_and_read_back_from_memory() {
    let mut f = Front::new(Plan::new(2, 8));
    let bytes = body(3, 1000);
    let (head, _) = exchange(&mut f, 0, &call("PUT", "obj", "", &bytes), STORED);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    let etag = etag_of(&head);
    assert_eq!(f.server.object("/obj"), Some(&bytes[..]));
    assert_eq!(f.server.requests(), 1, "the PUT");
    let want = ok_head(1000, &etag);
    let (got_head, got) = exchange(&mut f, 1, &get("obj", ""), want.len() + 1000);
    assert_eq!((got_head, got), (want, bytes));
    assert_eq!(
        f.server.requests(),
        2,
        "nothing more of the origin than the HEAD that describes it"
    );
    let counts = f.cache.counts();
    assert_eq!((counts.memory_hits(), counts.misses()), (1, 0));
    assert_eq!(
        (counts.writes_kept(), counts.relayed(), counts.reads()),
        (1, 1, 1)
    );
    assert!(f.let_go(&["obj"]), "every chunk free again");
}

#[test]
fn a_put_of_a_whole_block_then_a_get_on_one_connection() {
    let mut f = Front::new(Plan::new(1, 8));
    let bytes = body(4, BLOCK as usize);
    let request = [call("PUT", "big", "", &bytes), get("big", "")].concat();
    let want = STORED + ok_head(bytes.len(), "\"0123456789abcdef\"").len() + bytes.len();
    let got = exchange(&mut f, 0, &request, want);
    let whole = f.received(0);
    let (put_head, _) = split(&whole[..STORED]);
    let (get_head, got_body) = split(&whole[STORED..]);
    assert_eq!(get_head, ok_head(bytes.len(), &etag_of(&put_head)));
    assert_eq!(got_body, &bytes[..], "{}", got.0);
    assert_eq!(f.server.object("/big"), Some(&bytes[..]));
    assert_eq!(f.cache.counts().misses(), 0, "the PUT's block is the hit");
}

#[test]
fn a_completion_over_one_block_is_refused_before_its_body() {
    // A PUT's or a part's body that long is relayed as it arrives
    // (`stream`); a completion's, which the cache reads, is not.
    let mut f = Front::new(Plan::new(1, 8));
    let head = format!(
        "POST /bucket/big?uploadId=u1 HTTP/1.1\r\nHost: cache.test\r\nContent-Length: {}\r\n\r\n",
        BLOCK + 1
    );
    let (got, doc) = ask(&mut f, 0, head.as_bytes());
    assert!(got.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{got}");
    assert!(got.contains("Connection: close\r\n"), "{got}");
    assert!(String::from_utf8(doc)
        .unwrap()
        .contains("<Code>EntityTooLarge</Code>"));
    assert_eq!(f.server.requests(), 0, "nothing reached the origin");
    assert_eq!(f.peers[0].end, Some(End::Finished), "closed behind it");
}

#[test]
fn the_origins_refusals_are_passed_on_with_their_codes() {
    let mut f = Front::new(Plan::new(5, 8));
    let old = body(1, 300);
    let etag = f.put("obj", &old);
    // Read once: the path is known, and its block kept.
    let want = ok_head(300, &etag);
    let _: (String, Vec<u8>) = exchange(&mut f, 0, &get("obj", ""), want.len() + 300);
    f.server
        .script(Behavior::ErrorDocument(403, "AccessDenied"));
    let (denied, denied_doc) = ask(&mut f, 1, &call("PUT", "obj", "", &body(2, 10)));
    assert!(denied.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{denied}");
    assert!(String::from_utf8(denied_doc)
        .unwrap()
        .contains("<Code>AccessDenied</Code>"));
    let exists = "If-None-Match: *\r\n";
    let (refused, refused_doc) = ask(&mut f, 2, &call("PUT", "obj", exists, &body(2, 10)));
    assert!(
        refused.starts_with("HTTP/1.1 412 Precondition Failed\r\n"),
        "{refused}"
    );
    assert!(String::from_utf8(refused_doc)
        .unwrap()
        .contains("<Code>PreconditionFailed</Code>"));
    // A refusal changed nothing: the object is still a hit.
    let (got_head, got) = exchange(&mut f, 3, &get("obj", ""), want.len() + 300);
    assert_eq!((got_head, got), (want, old.clone()));
    assert_eq!(f.cache.counts().misses(), 1, "only the first read");
    // A failure of the origin may have changed it: the path is forgotten.
    for _ in 0..2 {
        f.server
            .script(Behavior::ErrorDocument(500, "InternalError"));
    }
    let (failed, failed_doc) = ask(&mut f, 4, &call("PUT", "obj", "", &body(2, 10)));
    assert!(failed.starts_with("HTTP/1.1 500 "), "{failed}");
    assert!(String::from_utf8(failed_doc)
        .unwrap()
        .contains("<Code>InternalError</Code>"));
    assert_eq!(f.cache.store().paths(), 0, "forgotten");
    assert_eq!(f.cache.counts().writes_forgotten(), 1);
}

#[test]
fn a_write_that_gets_no_answer_is_answered_503_and_its_path_forgotten() {
    let mut f = Front::new(Plan::new(3, 8));
    let old = body(1, 300);
    let etag = f.put("obj", &old);
    let want = ok_head(300, &etag);
    let _: (String, Vec<u8>) = exchange(&mut f, 0, &get("obj", ""), want.len() + 300);
    for _ in 0..2 {
        f.server.script(Behavior::CloseBeforeResponse);
    }
    let (head, doc) = ask(&mut f, 1, &call("PUT", "obj", "", &body(2, 10)));
    assert!(
        head.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
        "{head}"
    );
    assert!(head.contains("Retry-After: 1\r\n"), "{head}");
    assert!(String::from_utf8(doc)
        .unwrap()
        .contains("<Code>ServiceUnavailable</Code>"));
    assert_eq!(f.cache.store().paths(), 0, "forgotten");
    // The next read fills from the origin, which kept the old object.
    let (got_head, got) = exchange(&mut f, 2, &get("obj", ""), want.len() + 300);
    assert_eq!((got_head, got), (want, old));
    assert_eq!(f.cache.counts().misses(), 2);
}

#[test]
fn a_delete_forgets_the_path_and_the_next_read_asks_the_origin() {
    let mut f = Front::new(Plan::new(3, 8));
    let etag = f.put("obj", &body(1, 300));
    let want = ok_head(300, &etag);
    let _: (String, Vec<u8>) = exchange(&mut f, 0, &get("obj", ""), want.len() + 300);
    let delete = call("DELETE", "obj", "", b"");
    let (head, _) = ask(&mut f, 1, &delete);
    // The origin's answer, as it gave it.
    assert_eq!(head, "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
    assert_eq!(f.server.object("/obj"), None);
    assert_eq!(f.cache.store().paths(), 0);
    let (missing, missing_doc) = ask(&mut f, 2, &get("obj", ""));
    assert!(missing.starts_with("HTTP/1.1 404 "), "{missing}");
    assert!(String::from_utf8(missing_doc)
        .unwrap()
        .contains("<Code>NoSuchKey</Code>"));
}

#[test]
fn a_copy_forgets_its_destination() {
    let mut f = Front::new(Plan::new(3, 8));
    let (old, new) = (body(1, 300), body(2, 400));
    let etag = f.put("dst", &old);
    let _: String = f.put("src", &new);
    let want = ok_head(300, &etag);
    let _: (String, Vec<u8>) = exchange(&mut f, 0, &get("dst", ""), want.len() + 300);
    let copy = call("PUT", "dst", "x-amz-copy-source: /bucket/src\r\n", b"");
    let (head, doc) = ask(&mut f, 1, &copy);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(String::from_utf8(doc)
        .unwrap()
        .contains("<CopyObjectResult><ETag>"));
    assert_eq!(f.server.object("/dst"), Some(&new[..]));
    let (_, got) = ask(&mut f, 2, &get("dst", ""));
    assert_eq!(got, new, "filled again from the origin");
    assert_eq!(f.cache.counts().misses(), 2);
}

#[test]
fn what_s3_would_not_take_is_refused_without_the_origin() {
    let mut f = Front::new(Plan::new(4, 8));
    let chunked =
        b"PUT /bucket/obj HTTP/1.1\r\nHost: cache.test\r\nTransfer-Encoding: chunked\r\n\r\n";
    let no_length = b"PUT /bucket/obj HTTP/1.1\r\nHost: cache.test\r\n\r\n";
    // A copy from a bucket the cache does not know: whether the client
    // may read its source is not the cache's to say.
    let elsewhere = call("PUT", "obj", "x-amz-copy-source: /other/src\r\n", b"");
    let cases: [(&[u8], &str); 3] = [
        (chunked, "411 Length Required"),
        (no_length, "411 Length Required"),
        (&elsewhere, "501 Not Implemented"),
    ];
    for (i, (request, status)) in cases.iter().enumerate() {
        let (head, _) = ask(&mut f, i, request);
        assert!(
            head.starts_with(&format!("HTTP/1.1 {status}\r\n")),
            "{head}"
        );
    }
    assert_eq!(f.server.requests(), 0);
}
