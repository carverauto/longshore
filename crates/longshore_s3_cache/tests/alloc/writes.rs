// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Writes allocate nothing: a PUT kept and read back, a copy, a DELETE,
//! a listing, an upload begun, its parts kept and its completion read
//! back, an upload aborted, and PUTs under faults, each under the guard
//! once the front is built. The requests are made before the guard, and
//! what came back is read after it.

use crate::front::{body, call, get, split, Front, Plan, BLOCK};
use crate::rig::MS;
use longshore_common::io::alloc_guard::sealed;
use longshore_common::sim::Faults;

/// What a write carries that describes its object, and goes on with it.
const DESCRIBED: &str = "Content-Type: text/csv\r\nCache-Control: no-cache\r\n\
x-amz-meta-a: 1\r\nx-amz-meta-b: two\r\nIf-None-Match: *\r\n";

/// Each client in `clients` sends its request in turn, a second apart.
fn serve(f: &mut Front, clients: &[(usize, &[u8])]) -> bool {
    sealed(|| {
        for (i, request) in clients {
            f.start(*i, request, 1 << 20);
            f.wait(1_000 * MS);
        }
        clients.iter().all(|(i, _)| f.peers[*i].have > 0)
    })
}

/// The status line client `i` was answered with, past a `100 Continue`,
/// and the ETag, if any.
fn status(f: &mut Front, i: usize) -> (String, Option<String>) {
    let got = f.received(i);
    // A client that asked to be told before its body was.
    let got = got
        .strip_prefix(b"HTTP/1.1 100 Continue\r\n\r\n")
        .unwrap_or(&got);
    let (head, _) = split(got);
    let etag = head
        .lines()
        .find_map(|l| l.strip_prefix("ETag: ").map(str::to_string));
    (head.lines().next().unwrap_or_default().to_string(), etag)
}

/// Clients 8 to 12: the upload of `up`, whose parts' tags are `tags`,
/// completed and read back; an upload of `gone` begun, a part of it
/// stored and the upload aborted.
fn complete_and_abort(f: &mut Front, tags: &[String]) {
    let manifest = format!(
        "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber><ETag>{}</ETag></Part>\
         <Part><PartNumber>2</PartNumber><ETag>{}</ETag></Part></CompleteMultipartUpload>",
        tags[0], tags[1]
    );
    let gone = "gone?partNumber=1&uploadId=sim-upload-2";
    let more = [
        call("POST", "up?uploadId=sim-upload-1", "", manifest.as_bytes()),
        get("up", ""),
        call("POST", "gone?uploads", "", b""),
        call("PUT", gone, "", &body(5, BLOCK as usize)),
        call("DELETE", "gone?uploadId=sim-upload-2", "", b""),
    ];
    let clients: Vec<(usize, &[u8])> = (8..).zip(more.iter().map(Vec::as_slice)).collect();
    assert!(serve(f, &clients), "{:?}", f.peers);
    for i in 8..13 {
        let want = if i == 12 {
            "HTTP/1.1 204 No Content"
        } else {
            "HTTP/1.1 200 OK"
        };
        assert_eq!(status(f, i).0, want, "request {i}");
    }
}

#[test]
fn writes_allocate_nothing() {
    let mut f = Front::new(Plan::new(14, 8));
    let _: String = f.put("src", &body(1, 500));
    let block = BLOCK as usize;
    let first = "up?partNumber=1&uploadId=sim-upload-1";
    let second = "up?partNumber=2&uploadId=sim-upload-1";
    let requests = [
        call("PUT", "obj", DESCRIBED, &body(2, block)),
        get("obj", ""),
        call(
            "PUT",
            "dst",
            "x-amz-copy-source: /bucket/src\r\nx-amz-metadata-directive: REPLACE\r\nx-amz-meta-b: 2\r\n",
            b"",
        ),
        call("DELETE", "dst", "", b""),
        b"GET /bucket/?list-type=2 HTTP/1.1\r\nHost: cache.test\r\n\r\n".to_vec(),
        call("POST", "up?uploads", DESCRIBED, b""),
        call("PUT", first, "", &body(3, block)),
        call("PUT", second, "", &body(4, 10)),
    ];
    let clients: Vec<(usize, &[u8])> = requests.iter().map(Vec::as_slice).enumerate().collect();
    assert!(serve(&mut f, &clients), "{:?}", f.peers);
    let mut tags = Vec::new();
    for i in 0..requests.len() {
        let (line, etag) = status(&mut f, i);
        let want = if i == 3 {
            "HTTP/1.1 204 No Content"
        } else {
            "HTTP/1.1 200 OK"
        };
        assert_eq!(line, want, "request {i}");
        if i >= 6 {
            tags.push(etag.unwrap().replace('"', "&quot;"));
        }
    }
    let (head, _) = split(&f.received(1));
    assert!(
        head.contains("x-amz-meta-b: two\r\n"),
        "read back described: {head}"
    );
    complete_and_abort(&mut f, &tags);
    let counts = f.cache.counts();
    assert_eq!(
        (counts.writes_kept(), counts.parts_kept(), counts.listings()),
        (2, 3, 1)
    );
    assert_eq!(
        counts.memory_hits(),
        3,
        "the PUT's block, and the upload's two"
    );
}

#[test]
fn writes_under_faults_allocate_nothing() {
    let mut plan = Plan::new(3, 8);
    plan.faults = Faults::NONE
        .with_short_send(200_000)
        .with_partial_recv(200_000)
        .with_delay(100_000);
    let mut f = Front::new(plan);
    let block = BLOCK as usize;
    let requests = [
        call("PUT", "a", "", &body(1, block)),
        call(
            "PUT",
            "b",
            "Expect: 100-continue\r\n",
            &body(2, 3 * block / 4),
        ),
        [call("PUT", "c", "", &body(3, 5000)), get("c", "")].concat(),
    ];
    let clients: Vec<(usize, &[u8])> = requests.iter().map(Vec::as_slice).enumerate().collect();
    assert!(serve(&mut f, &clients), "{:?}", f.peers);
    for i in 0..3 {
        assert_eq!(status(&mut f, i).0, "HTTP/1.1 200 OK", "request {i}");
    }
    assert_eq!(f.server.object("/a"), Some(&body(1, block)[..]));
    assert_eq!(f.server.object("/b"), Some(&body(2, 3 * block / 4)[..]));
    assert_eq!(f.cache.counts().writes_kept(), 3);
}

#[test]
fn bodies_relayed_as_they_arrive_allocate_nothing() {
    let mut plan = Plan::new(3, 8);
    plan.stream_chunks = 2;
    let mut f = Front::new(plan);
    let big = body(9, crate::front::OBJECT_MOST as usize);
    let put = call("PUT", "big", "", &big);
    let part_of = body(8, 3 * BLOCK as usize);
    let refused = call("PUT", "nope", "", &part_of);
    // Four blocks through two chunks; then one the origin refuses on
    // its head, its body read and let go of.
    assert!(serve(&mut f, &[(0, &put)]));
    f.server
        .script(longshore_http_client::server::Behavior::RefuseOnHead(403));
    assert!(serve(&mut f, &[(1, &refused)]));
    assert_eq!(status(&mut f, 0).0, "HTTP/1.1 200 OK");
    assert_eq!(status(&mut f, 1).0, "HTTP/1.1 403 Forbidden");
    assert_eq!(f.server.object("/big"), Some(&big[..]));
    assert_eq!(f.cache.counts().streams(), 2);
}
