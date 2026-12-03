// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The runs of the paths that turn on what the cache knows of an
//! object, for the trace hash of each (`paths`): the first sight of a
//! path, an object that changed or went away behind the cache, fetches
//! that wait their turn, and one key under two origins.

use super::drive::{parts, Drive, WHOLE};
use super::origin::{body, World, BLOCK, PATHS};
use super::paths::{known, mark, rest, Run, A, CHUNKS, FILLED, ONCE, ROOM, SIZES, TAIL, THREE};
use longshore_common::sim::Faults;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::store::{Path, StoreSizes, Version};

/// Request 1 asks which object is at `key` while the origin treats its
/// next request as `scripted`: an object of three blocks is at `a`.
fn sight(key: &str, scripted: Behavior) -> (Drive, Run) {
    let mut d = Drive::new(CHUNKS, ONCE);
    let _: Vec<u8> = d.w.put("a", &body(1, THREE));
    d.w.server.script(scripted);
    let from = mark(&d);
    assert!(d.sight(key, 1).is_ok());
    let run = rest(&mut d, from);
    (d, run)
}

pub fn a_first_sight() -> Run {
    let (d, run) = sight("a", Behavior::Normal);
    let size = d.w.store.known(A).map(|known| known.size());
    assert_eq!((size, d.w.store.paths()), (Some(THREE as u64), 1));
    run
}

pub fn no_object() -> Run {
    let (d, run) = sight("nope", Behavior::Normal);
    assert_eq!((d.w.store.paths(), run.counts.refused()), (0, 1));
    run
}

pub fn no_etag() -> Run {
    let nameless = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n";
    let (d, run) = sight("a", Behavior::Raw(nameless));
    assert_eq!((d.w.store.paths(), run.counts.wrong()), (0, 1));
    run
}

/// Request 1 wants the tail of `a`, whose first block is cached, after
/// `behind` happened at the origin: the path is forgotten, and with it
/// what was held of it.
fn left(behind: impl FnOnce(&mut Drive)) -> Run {
    let (mut d, old, _) = known(SIZES, THREE);
    assert!(d.want("a", 0, 0).is_ok());
    assert_eq!(d.settle(), [(0, FILLED)]);
    behind(&mut d);
    let from = mark(&d);
    assert!(d.want("a", 2, 1).is_ok());
    let run = rest(&mut d, from);
    assert_eq!((d.w.store.known(A), run.blocks), (None, 0));
    assert_eq!(d.cached(old, 0, WHOLE), None);
    run
}

pub fn changed() -> Run {
    let run = left(|d| {
        let _: Vec<u8> = d.w.put("a", &body(2, THREE));
    });
    assert_eq!(run.counts.changed(), 1);
    run
}

pub fn gone() -> Run {
    let run = left(|d| d.w.erase("a"));
    assert_eq!(run.counts.refused(), 1);
    run
}

/// The tail of `a`, as it was asked for, of an object of another ETag.
pub fn another_etag() -> Run {
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{THREE}\r\n\
         Content-Length: {TAIL}\r\nETag: \"another\"\r\n\r\n",
        2 * WHOLE,
        THREE - 1
    );
    let mut answer = head.into_bytes();
    answer.extend_from_slice(&body(3, TAIL));
    let other = Behavior::Raw(Box::leak(answer.into_boxed_slice()));
    left(|d| d.w.server.script(other))
}

pub fn a_burst() -> Run {
    let (mut d, version, bytes) = known(ROOM, 5 * WHOLE);
    let from = mark(&d);
    for block in 0..5 {
        assert!(d.want("a", block, u64::from(block)).is_ok());
    }
    assert_eq!((d.fills.in_flight(), d.fills.queued()), (1, 4));
    let run = rest(&mut d, from);
    assert_eq!((run.counts.waited(), run.blocks), (4, 5));
    for (block, wanted) in bytes.chunks(WHOLE).enumerate() {
        let cached = d.cached(version, block as u32, WHOLE);
        assert_eq!(cached.as_deref(), Some(wanted), "block {block}");
    }
    run
}

/// A block of `a` waits its turn behind one of `b`, and the cache
/// learns meanwhile that `a` is another object: nothing is asked.
pub fn a_late_turn() -> Run {
    let (mut d, _, _) = known(ROOM, THREE);
    let _: Vec<u8> = d.w.put("b", &body(2, 900));
    let _: Version = d.learn("b");
    let from = mark(&d);
    assert!(d.want("b", 0, 0).is_ok() && d.want("a", 1, 1).is_ok());
    assert_eq!((d.fills.in_flight(), d.fills.queued()), (1, 1));
    let other = (&b"\"another\""[..], THREE as u64);
    let new = d.w.store.learn(&mut d.w.x, A, other, 0).expect("learned");
    let run = rest(&mut d, from);
    let counts = run.counts;
    assert_eq!(
        (counts.blocks(), counts.waited(), counts.changed()),
        (1, 1, 1)
    );
    assert_eq!((d.version("a"), run.blocks), (Some(new), 1));
    run
}

/// The same block of the key `a` under two origins, each through its
/// own store on its own connection.
pub fn two_origins() -> Run {
    let store = StoreSizes::new(CHUNKS, PATHS).with_block(BLOCK);
    let w = World::with_origins(1, Faults::default(), store, 2);
    let (mut d, bytes) = (Drive::on(w, SIZES), body(1, THREE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let paths = [A, Path::new(1, b"a")];
    for (tag, path) in (8..).zip(paths) {
        assert!(d.fills.sight(&mut parts(&mut d.w), path, tag).is_ok());
        d.audit();
    }
    let mut seen = d.settle();
    seen.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(seen, [(8, FILLED), (9, FILLED)]);
    let versions = paths.map(|path| d.w.store.known(path).expect("learned").version());
    let from = mark(&d);
    for (tag, (path, version)) in (1..).zip(paths.into_iter().zip(versions)) {
        let wanted = d.fills.want(&mut parts(&mut d.w), path, (version, 1), tag);
        assert!(wanted.is_ok());
        d.audit();
    }
    let run = rest(&mut d, from);
    for version in versions {
        assert_eq!(
            d.cached(version, 1, WHOLE).unwrap(),
            bytes[WHOLE..2 * WHOLE]
        );
    }
    let connects = [d.w.origins[0].connects(), d.w.origins[1].connects()];
    assert_eq!((connects, run.blocks), ([1, 1], 2));
    run
}
