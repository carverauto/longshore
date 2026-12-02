// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `through`: the read after a write is a hit with the write's bytes; a
//! delete is a 404 after; a read that meets a write of its key at the
//! origin is answered from the origin and keeps nothing; a write whose
//! outcome is unknown forgets the path; a path kept from an earlier run
//! is confirmed once before its first hit; and a client's notice that
//! it wrote around the cache forgets the path.

use crate::front::{body, call, get, split, Front, Plan};
use crate::writes::{ask, etag_of, exchange, ok_head, origin_head, STORED};
use longshore_http_client::server::Behavior;
use longshore_s3_cache::store::Path;

/// A front of `peers` clients whose cache keeps everything `through`.
fn front(peers: u32) -> Front {
    let mut plan = Plan::new(peers, 8);
    plan.modes = Some("0: through\n");
    Front::new(plan)
}

/// Client `i` reads `key` whole: its bytes.
fn read(f: &mut Front, i: usize, key: &str) -> Vec<u8> {
    let (head, got) = ask(f, i, &get(key, ""));
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    got
}

#[test]
fn the_read_after_a_write_is_a_hit_with_its_bytes() {
    let mut f = front(3);
    let _: String = f.put("k", &body(1, 700));
    assert_eq!(read(&mut f, 0, "k"), body(1, 700));
    let new = body(2, 700);
    let (head, _) = exchange(&mut f, 1, &call("PUT", "k", "", &new), STORED);
    let etag = etag_of(&head);
    let before = f.server.requests();
    let want = ok_head(700, &etag);
    let got = exchange(&mut f, 2, &get("k", ""), want.len() + 700);
    assert_eq!(got, (want, new));
    assert_eq!(
        f.server.requests(),
        before + 1,
        "no request left for the origin but the HEAD that describes it"
    );
}

#[test]
fn a_delete_answered_then_a_read_is_a_404() {
    let mut f = front(3);
    let _: String = f.put("k", &body(1, 700));
    let _: Vec<u8> = read(&mut f, 0, "k");
    let (head, _) = ask(&mut f, 1, &call("DELETE", "k", "", b""));
    assert!(head.starts_with("HTTP/1.1 204 No Content\r\n"), "{head}");
    let (missing, _) = ask(&mut f, 2, &get("k", ""));
    assert!(
        missing.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "{missing}"
    );
}

#[test]
fn a_read_that_meets_a_write_in_flight_is_answered_from_the_origin() {
    let mut f = front(5);
    let (old, new) = (body(1, 700), body(2, 700));
    let etag = f.put("k", &old);
    let want = origin_head(700, &etag).len() + 700;
    assert_eq!(read(&mut f, 0, "k"), old);
    // The write reaches the origin, which never answers it. The cache
    // sends a client's write once: the client is told to try again.
    f.server.script(Behavior::Stall);
    let before = f.server.requests();
    f.start(1, &call("PUT", "k", "", &new), STORED);
    while f.server.requests() == before {
        f.steps(1);
    }
    let hits = f.cache.counts().memory_hits();
    f.start(2, &get("k", ""), want);
    while f.peers[2].end.is_none() {
        f.steps(1);
    }
    let whole = f.received(2);
    let (head, got) = split(&whole);
    assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{head}");
    assert_eq!(got, &old[..], "the origin has not taken the write yet");
    assert_eq!(f.server.requests(), before + 3, "the PUT, a HEAD and a GET");
    let counts = f.cache.counts();
    // Of no more than a block: the origin answers the GET whole.
    assert_eq!((counts.memory_hits(), counts.passed_blocks()), (hits, 0));
    f.wait(10_000_000_000);
    let (unanswered, _) = split(&f.received(1));
    assert!(unanswered.starts_with("HTTP/1.1 503 "), "{unanswered}");
    assert_eq!(f.server.object("/k"), Some(&old[..]));
    // Tried again and answered, its version is what the cache holds.
    let (stored, _) = exchange(&mut f, 3, &call("PUT", "k", "", &new), STORED);
    assert!(stored.starts_with("HTTP/1.1 200 OK\r\n"), "{stored}");
    assert_eq!(f.server.object("/k"), Some(&new[..]));
    assert_eq!(read(&mut f, 4, "k"), new);
    assert_eq!(
        f.cache.counts().memory_hits(),
        hits + 1,
        "the write's block"
    );
}

#[test]
fn a_write_of_unknown_outcome_forgets_the_path() {
    let mut f = front(3);
    let _: String = f.put("k", &body(1, 300));
    let _: Vec<u8> = read(&mut f, 0, "k");
    for _ in 0..2 {
        f.server.script(Behavior::CloseBeforeResponse);
    }
    let (head, _) = ask(&mut f, 1, &call("PUT", "k", "", &body(2, 10)));
    assert!(head.starts_with("HTTP/1.1 503 "), "{head}");
    assert!(f.cache.store().known(Path::new(0, b"k")).is_none());
}

/// A front whose cache keeps everything under `modes`, with `bytes` at
/// `k` at the origin and known to the store as from an earlier run.
fn kept(modes: &'static str, bytes: &[u8]) -> Front {
    let mut plan = Plan::new(3, 8);
    plan.modes = Some(modes);
    let mut f = Front::new(plan);
    f.restored("k", bytes);
    f
}

#[test]
fn a_path_kept_from_an_earlier_run_is_confirmed_once_before_its_first_hit() {
    let bytes = body(1, 300);
    let mut f = kept("0: through\n", &bytes);
    let before = f.server.requests();
    assert_eq!(read(&mut f, 0, "k"), bytes);
    assert_eq!(f.server.requests(), before + 1, "one question");
    assert_eq!(
        f.cache.fills().counts().blocks(),
        0,
        "the kept block served"
    );
    assert_eq!(read(&mut f, 1, "k"), bytes);
    assert_eq!(f.server.requests(), before + 1, "asked once");
}

#[test]
fn a_path_written_directly_while_the_cache_was_down_is_found_at_the_first_read() {
    let (old, new) = (body(1, 300), body(2, 300));
    let mut f = kept("0: through\n", &old);
    let _: String = f.put("k", &new);
    assert_eq!(read(&mut f, 0, "k"), new);
    assert_eq!(read(&mut f, 1, "k"), new);
    assert_eq!(f.cache.fills().counts().changed(), 1, "another ETag found");
}

#[test]
fn a_notice_of_a_direct_write_forgets_the_path() {
    let mut f = front(4);
    let old = body(1, 300);
    let _: String = f.put("k", &old);
    assert_eq!(read(&mut f, 0, "k"), old);
    let new = body(2, 300);
    let _: String = f.put("k", &new);
    // Until the notice, the object as it was.
    assert_eq!(read(&mut f, 1, "k"), old);
    let notice = call("POST", "k?x-longshore-notice", "", b"");
    let (head, _) = ask(&mut f, 2, &notice);
    assert!(head.starts_with("HTTP/1.1 204 No Content\r\n"), "{head}");
    assert_eq!(f.cache.counts().notices(), 1);
    assert_eq!(read(&mut f, 3, "k"), new);
}
