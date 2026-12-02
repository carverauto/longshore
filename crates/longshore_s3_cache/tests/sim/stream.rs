// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A body of more than a block, relayed as it arrives: whole at the
//! origin, held a few chunks at a time, nothing of it kept, and every
//! chunk free again however the call ends.

use crate::front::{body, call, get, Front, Plan, BLOCK, OBJECT_MOST};
use crate::writes::{ask, etag_of};
use longshore_common::sim::Faults;
use longshore_http_client::server::Behavior;

const MS: u64 = 1_000_000;

/// A front of `peers` clients whose bodies relayed as they arrive hold
/// two chunks at most, of a store of eight.
fn front(peers: u32, faults: Faults) -> Front {
    let mut plan = Plan::new(peers, 8);
    plan.stream_chunks = 2;
    plan.faults = faults;
    Front::new(plan)
}

/// A PUT of `bytes` at `key`, through client `i`, and its answer.
fn put(f: &mut Front, i: usize, key: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    ask(f, i, &call("PUT", key, "", bytes))
}

#[test]
fn a_put_of_more_blocks_than_its_chunks_reaches_the_origin_whole() {
    let mut f = front(2, Faults::NONE);
    let bytes = body(3, OBJECT_MOST as usize);
    let (head, doc) = put(&mut f, 0, "big", &bytes);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert!(doc.is_empty());
    assert_eq!(f.server.object("/big"), Some(&bytes[..]));
    assert_eq!(f.broken, None, "the books agree throughout");
    let counts = f.cache.counts();
    assert_eq!(counts.writes_kept(), 0, "nothing of it kept");
    // Four blocks through two chunks: the client waited for the origin.
    assert_eq!(counts.streams(), 1);
    assert!(counts.stream_waits() > 0, "{counts:?}");
    assert!(f.let_go(&[]), "every chunk free once answered");
    // Read back: filled from the origin, the ETag it gave.
    let (read, got) = ask(&mut f, 1, &get("big", ""));
    assert!(read.starts_with("HTTP/1.1 200 OK\r\n"), "{read}");
    assert_eq!(etag_of(&read), etag_of(&head));
    assert_eq!(got, bytes);
}

#[test]
fn a_part_of_more_than_a_block_is_relayed_and_its_upload_not_kept() {
    let mut f = front(5, Faults::NONE);
    let (begun, doc) = ask(&mut f, 0, &call("POST", "obj?uploads", "", b""));
    assert!(begun.starts_with("HTTP/1.1 200 OK\r\n"), "{begun}");
    let doc = String::from_utf8(doc).unwrap();
    let from = doc.find("<UploadId>").unwrap() + "<UploadId>".len();
    let id = doc[from..doc.find("</UploadId>").unwrap()].to_string();
    let parts = [body(1, 3 * BLOCK as usize + 7), body(2, 100)];
    let mut tags = Vec::new();
    for (n, bytes) in parts.iter().enumerate() {
        let target = format!("obj?partNumber={}&uploadId={id}", n + 1);
        let (head, _) = put(&mut f, n + 1, &target, bytes);
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
        tags.push(etag_of(&head).replace('"', "&quot;"));
    }
    let manifest = format!(
        "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>{}</ETag></Part>\
         <Part><PartNumber>2</PartNumber><ETag>{}</ETag></Part></CompleteMultipartUpload>",
        tags[0], tags[1]
    );
    let target = format!("obj?uploadId={id}");
    let (done, _) = ask(&mut f, 3, &call("POST", &target, "", manifest.as_bytes()));
    assert!(done.starts_with("HTTP/1.1 200 OK\r\n"), "{done}");
    let whole = [parts[0].clone(), parts[1].clone()].concat();
    assert_eq!(f.server.object("/obj"), Some(&whole[..]));
    assert_eq!(f.cache.store().paths(), 0, "the upload was not kept");
    assert!(f.let_go(&[]), "every chunk free");
    let (_, got) = ask(&mut f, 4, &get("obj", ""));
    assert_eq!(got, whole);
}

#[test]
fn an_origin_that_refuses_the_call_after_its_body_is_passed_on() {
    let mut f = front(2, Faults::NONE);
    f.server.allow_access_keys(&["NOBODY"]);
    let bytes = body(4, OBJECT_MOST as usize);
    let (head, doc) = put(&mut f, 0, "big", &bytes);
    assert!(head.starts_with("HTTP/1.1 403 "), "{head}");
    assert!(String::from_utf8(doc).unwrap().contains("<Code>"));
    assert_eq!(f.server.object("/big"), None);
    assert_eq!(f.cache.counts().streams_cut(), 0, "the body was whole");
    f.wait(100 * MS);
    assert!(f.let_go(&[]), "every chunk free");
    assert_eq!(f.broken, None);
}

#[test]
fn a_refusal_on_the_head_is_answered_once_the_rest_of_the_body_is_read() {
    let mut f = front(2, Faults::NONE);
    f.server.script(Behavior::RefuseOnHead(403));
    let bytes = body(4, OBJECT_MOST as usize);
    let (head, _) = put(&mut f, 0, "big", &bytes);
    assert!(head.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{head}");
    // The client sent its body whole: it was read, and the connection is
    // kept for the next request.
    assert!(!head.contains("Connection: close"), "{head}");
    assert_eq!(
        f.cache.counts().streams_cut(),
        1,
        "answered before the body was whole"
    );
    assert_eq!(f.server.object("/big"), None);
    f.wait(100 * MS);
    assert!(f.let_go(&[]), "every chunk free");
    assert_eq!(f.broken, None);
}

#[test]
fn a_client_waiting_to_continue_is_refused_before_it_sends_its_body() {
    let mut f = front(1, Faults::NONE);
    f.server.script(Behavior::RefuseOnHead(403));
    let head = format!(
        "PUT /bucket/big HTTP/1.1\r\nHost: cache.test\r\nContent-Length: {OBJECT_MOST}\r\n\
         Expect: 100-continue\r\n\r\n"
    );
    f.start(0, head.as_bytes(), 1 << 20);
    f.wait(1_000 * MS);
    let got = String::from_utf8_lossy(&f.received(0)).into_owned();
    // No `100 Continue` first: the origin never said it.
    assert!(got.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{got}");
    assert!(got.contains("Connection: close\r\n"), "{got}");
    assert_eq!(f.server.object("/big"), None);
    assert!(f.let_go(&[]), "every chunk free");
    assert_eq!(f.broken, None);
}

#[test]
fn a_client_gone_quiet_halfway_holds_nothing_once_its_call_ends() {
    let mut f = front(1, Faults::NONE);
    // A length of four blocks, and a block and a half of it sent.
    let half = body(5, BLOCK as usize * 3 / 2);
    let head = format!(
        "PUT /bucket/big HTTP/1.1\r\nHost: cache.test\r\nContent-Length: {}\r\n\r\n",
        OBJECT_MOST
    );
    f.start(0, &[head.as_bytes(), &half].concat(), 1 << 20);
    // Past the bound on a client's body, and the origin's on the call.
    f.wait(120_000 * MS);
    assert_eq!(
        f.server.object("/big"),
        None,
        "nothing of half a body stored"
    );
    assert!(f.let_go(&[]), "every chunk free");
    assert_eq!(f.broken, None);
}

#[test]
fn a_put_on_a_network_that_cuts_sends_and_receives_short_loses_no_byte() {
    let faults = Faults::NONE
        .with_short_send(300_000)
        .with_partial_recv(300_000);
    let mut f = front(1, faults);
    let bytes = body(6, OBJECT_MOST as usize - 99);
    let (head, _) = put(&mut f, 0, "cut", &bytes);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(f.server.object("/cut"), Some(&bytes[..]));
    assert!(f.let_go(&[]));
    assert_eq!(f.broken, None);
}
