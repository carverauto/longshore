// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The modes of prefixes: a key under no mode relayed and nothing of it
//! kept, whole, in ranges, by HEAD, written and listed; the longest
//! prefix deciding; an `immutable` hit asking nothing, and an object
//! rewritten around the cache found at the fill of a block; and an
//! object that changes while a response is on its way ending that
//! response failed, cached or not.

use crate::front::{body, call, get, head, split, Front, Plan, BLOCK};
use crate::peer::End;
use crate::writes::{ask, exchange, masked, ok_head, origin_head, STORED};
use longshore_s3_cache::modes::Mode;

/// A front of `peers` clients whose cache keeps `data/` under
/// `immutable` and `data/live/` under `validate`, and nothing else.
fn front(peers: u32) -> Front {
    let mut plan = Plan::new(peers, 8);
    plan.modes = Some("0:data/ immutable\n0:data/live/ validate\n");
    Front::new(plan)
}

/// Whether every chunk is free: nothing held, nothing cached.
fn all_free(f: &Front) -> bool {
    let memory = f.cache.store().config().memory() as usize;
    f.cache.extents().free_count() == memory
}

#[test]
fn a_key_under_no_mode_is_relayed_and_nothing_of_it_is_kept() {
    let mut f = front(6);
    let len = 3 * BLOCK as usize + 99;
    let bytes = body(1, len);
    let etag = f.put("other/x", &bytes);
    let want = origin_head(len, &etag);
    for i in 0..2 {
        let before = f.server.requests();
        let (head, got) = exchange(&mut f, i, &get("other/x", ""), want.len() + len);
        assert_eq!((masked(&head), got), (want.clone(), bytes.clone()));
        assert_eq!(f.server.requests() - before, 5, "a HEAD and a GET a block");
    }
    // A range across two blocks, and a HEAD.
    let first = BLOCK as usize - 10;
    let range = format!("Range: bytes={first}-{}\r\n", first + 19);
    let (part, got) = ask(&mut f, 2, &get("other/x", &range));
    assert!(
        part.starts_with("HTTP/1.1 206 Partial Content\r\n"),
        "{part}"
    );
    assert_eq!(got, &bytes[first..first + 20]);
    let (only, nothing) = ask(&mut f, 3, &head("other/x", ""));
    assert_eq!((masked(&only), nothing.len()), (want, 0));
    let (missing, _) = ask(&mut f, 4, &get("other/none", ""));
    assert!(
        missing.starts_with("HTTP/1.1 404 Not Found\r\n"),
        "{missing}"
    );
    // Each relayed, the 404 too: the origin answers it, as it answers a
    // range of less than a block, whole.
    let counts = f.cache.counts();
    assert_eq!((counts.passed(), counts.misses()), (5, 0));
    assert_eq!(counts.passed_blocks(), 8);
    assert_eq!(f.cache.store().paths(), 0, "nothing learned");
    assert!(all_free(&f), "nothing held");
}

#[test]
fn a_write_and_a_listing_under_no_mode_keep_nothing() {
    let mut f = front(3);
    let bytes = body(2, 500);
    let (stored, _) = exchange(&mut f, 0, &call("PUT", "other/y", "", &bytes), STORED);
    assert!(stored.starts_with("HTTP/1.1 200 OK\r\n"), "{stored}");
    assert_eq!(f.server.object("/other/y"), Some(&bytes[..]));
    assert_eq!(f.cache.counts().writes_kept(), 0);
    let (listed, doc) = ask(&mut f, 1, &get("?list-type=2&prefix=other%2F", ""));
    assert!(listed.starts_with("HTTP/1.1 200 OK\r\n"), "{listed}");
    assert!(String::from_utf8(doc)
        .unwrap()
        .contains("<Key>other/y</Key>"));
    assert_eq!(f.cache.counts().listed(), 0);
    assert_eq!(f.cache.store().paths(), 0, "nothing learned");
    let (_, got) = ask(&mut f, 2, &get("other/y", ""));
    assert_eq!((got, f.cache.counts().passed()), (bytes, 1));
    assert!(all_free(&f));
}

#[test]
fn the_longest_prefix_decides() {
    let mut f = front(4);
    let modes = f.cache.modes().expect("a table of modes");
    assert_eq!(modes.mode(0, b"data/live/x"), Some(Mode::Validate));
    assert_eq!(modes.mode(0, b"data/x"), Some(Mode::Immutable));
    assert_eq!(modes.mode(0, b"datum"), None);
    let still = ok_head(100, &f.put("data/x", &body(3, 100)));
    let live = ok_head(100, &f.put("data/live/x", &body(3, 100)));
    let _: (String, Vec<u8>) = exchange(&mut f, 0, &get("data/x", ""), still.len() + 100);
    let _: (String, Vec<u8>) = exchange(&mut f, 1, &get("data/live/x", ""), live.len() + 100);
    let before = (f.server.requests(), f.cache.fills().counts().confirms());
    let _: (String, Vec<u8>) = exchange(&mut f, 2, &get("data/x", ""), still.len() + 100);
    assert_eq!(f.server.requests(), before.0, "immutable: nothing asked");
    let _: (String, Vec<u8>) = exchange(&mut f, 3, &get("data/live/x", ""), live.len() + 100);
    assert_eq!(f.server.requests(), before.0 + 1, "validate: asked");
    assert_eq!(f.cache.fills().counts().confirms(), before.1 + 1);
}

#[test]
fn an_object_rewritten_around_the_cache_is_found_at_the_fill_of_a_block() {
    let mut f = front(4);
    let len = 2 * BLOCK as usize;
    let old = body(4, len);
    let _: String = f.put("data/obj", &old);
    // Its first block cached.
    let first = "Range: bytes=0-99\r\n";
    let (_, got) = ask(&mut f, 0, &get("data/obj", first));
    assert_eq!(got, &old[..100]);
    let new = body(5, len);
    let _: String = f.put("data/obj", &new);
    // A hit asks nothing, and is the object as it was.
    let before = f.server.requests();
    let (_, hit) = ask(&mut f, 1, &get("data/obj", first));
    assert_eq!((hit, f.server.requests()), (old[..100].to_vec(), before));
    // A block not cached is refused at the old version: the path is
    // forgotten, and the read answered from the new object.
    let second = format!("Range: bytes={}-{}\r\n", BLOCK, BLOCK + 99);
    let (_, fetched) = ask(&mut f, 2, &get("data/obj", &second));
    let at = BLOCK as usize;
    assert_eq!(fetched, &new[at..at + 100]);
    let (_, again) = ask(&mut f, 3, &get("data/obj", first));
    assert_eq!(again, &new[..100], "the old version is gone");
}

/// Client 0 reads `key`, an object of four blocks, one piece at a time;
/// the object changes at the origin once some of it was received. What
/// the client got.
fn changed_midway(modes: &'static str, key: &str) -> (Option<End>, Vec<u8>, Vec<u8>) {
    let mut plan = Plan::new(1, 8);
    plan.modes = Some(modes);
    plan.window = 1;
    let mut f = Front::new(plan);
    let len = 4 * BLOCK as usize;
    let old = body(6, len);
    let _: String = f.put(key, &old);
    f.start(0, &get(key, ""), len + 4096);
    for _ in 0..20_000 {
        if f.received(0).len() > 200 {
            break;
        }
        f.step();
    }
    let _: String = f.put(key, &body(7, len));
    f.wait(2_000_000_000);
    let got = f.received(0);
    let (_, bytes) = split(&got);
    (f.peers[0].end, bytes.to_vec(), old)
}

#[test]
fn a_change_during_a_response_ends_it_failed() {
    for (modes, key) in [
        ("0:data/ immutable\n", "data/obj"),
        ("0:data/ immutable\n", "other"),
    ] {
        let (end, got, old) = changed_midway(modes, key);
        assert_eq!(end, Some(End::Finished), "{key}: cut, not whole");
        assert!(got.len() < old.len(), "{key}: {} bytes", got.len());
        assert_eq!(
            got,
            &old[..got.len()],
            "{key}: only the old version's bytes"
        );
    }
}
