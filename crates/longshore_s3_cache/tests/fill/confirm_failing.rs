// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Questions whether a path is still at a version that confirm nothing:
//! no answer, a status that is no success, an answer that says nothing
//! of the version, a path that left the version meanwhile, an object the
//! store cannot keep, and a network that resets. The request fails, and
//! only an answer that the object is another, or gone, changes what the
//! cache holds.

use super::confirming::{confirm, confirm_at, drive, hold, kept, Held, THREE};
use super::drive::Drive;
use super::origin::{body, World, MS};
use super::sighting::{confirmed, object};
use longshore_common::io::Io;
use longshore_common::sim::Faults;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillError, FillSizes, Outcome};
use longshore_s3_cache::store::{Path, ETAG_MOST};

fn failed(tag: u64, why: Failure) -> [(u64, Outcome); 1] {
    [(tag, Outcome::Failed(why))]
}

/// A head of status `status` with the ETag `etag`, quotes and all, and a
/// length of `len` if one is given.
fn raw(status: &str, etag: &[u8], len: Option<u32>) -> &'static [u8] {
    let etag = String::from_utf8_lossy(etag);
    let length = len.map_or(String::new(), |n| format!("Content-Length: {n}\r\n"));
    let head = format!("HTTP/1.1 {status}\r\nETag: {etag}\r\n{length}\r\n");
    Box::leak(head.into_bytes().into_boxed_slice())
}

#[test]
fn no_answer_keeps_the_path_as_it_was() {
    let within = 50 * MS;
    let mut d = Drive::new(
        8,
        FillSizes::new(8, 128)
            .with_attempts(1)
            .with_within_ns(within),
    );
    let held = hold(&mut d, "a", body(1, THREE));
    let before = d.w.server.requests();
    for (tag, behavior) in [(1, Behavior::CloseBeforeResponse), (2, Behavior::Stall)] {
        d.w.server.script(behavior);
        assert!(confirm(&mut d, "a", tag).is_ok());
        assert_eq!(d.settle(), failed(tag, Failure::Transport));
        kept(&mut d, "a", &held);
    }
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(d.fills.counts().lost(), 2);
    // The next is answered.
    assert!(confirm(&mut d, "a", 3).is_ok());
    assert_eq!(d.settle(), [(3, Outcome::Filled)]);
    assert!(confirmed(&d, "a") > held.confirmed);
}

#[test]
fn a_status_that_is_no_success_keeps_the_path() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(2, THREE));
    let before = d.w.server.requests();
    for (tag, status) in [(1, 403), (2, 412), (3, 500), (4, 503), (5, 301)] {
        d.w.server.script(Behavior::Status(status));
        assert!(confirm(&mut d, "a", tag).is_ok());
        assert_eq!(d.settle(), failed(tag, Failure::Origin(status)));
        kept(&mut d, "a", &held);
    }
    assert_eq!(d.w.server.requests(), before + 5, "one request each");
    let counts = d.fills.counts();
    assert_eq!((counts.confirms(), counts.refused()), (5, 5));
}

#[test]
fn an_answer_that_says_nothing_of_the_version_keeps_the_path() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(3, THREE));
    let size = THREE as u32;
    let answers: [&'static [u8]; 4] = [
        // Not modified, of another ETag.
        raw("304 Not Modified", b"\"another\"", None),
        // An object without an ETag, or without a length.
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n",
        raw("200 OK", &held.etag, None),
        // A success that is no answer about an object.
        raw("204 No Content", &held.etag, Some(0)),
    ];
    for (tag, head) in (1..).zip(answers) {
        d.w.server.script(Behavior::Raw(head));
        assert!(confirm(&mut d, "a", tag).is_ok());
        assert_eq!(d.settle(), failed(tag, Failure::Body), "{tag}");
        kept(&mut d, "a", &held);
    }
    assert_eq!(d.fills.counts().wrong(), 4);
    // The same object, said in full, confirms.
    d.w.server
        .script(Behavior::Raw(raw("200 OK", &held.etag, Some(size))));
    assert!(confirm(&mut d, "a", 5).is_ok());
    assert_eq!(d.settle(), [(5, Outcome::Filled)]);
    assert!(confirmed(&d, "a") > held.confirmed);
}

#[test]
fn a_path_that_left_its_version_while_asked_is_told_it_changed() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(4, THREE));
    let path = Path::new(0, b"a");
    assert!(confirm(&mut d, "a", 1).is_ok());
    // Learned anew while the question is on its way: which of what the
    // cache knows now and the answer is newer is not known, so neither is
    // kept, and the request looks again.
    let now = d.w.io.now_ns();
    let newer = d.w.store.learn(&mut d.w.x, path, (b"\"newer\"", 5), now);
    assert!(newer.is_ok(), "the store learns");
    assert_eq!(d.settle(), failed(1, Failure::Changed));
    assert_eq!((d.version("a"), d.w.store.paths()), (None, 0));
    assert_eq!(d.cached(held.version, 0, 10), None);
    // Forgotten while it waits its turn, and it is not asked at all.
    let mut e = Drive::new(8, FillSizes::new(1, 64).with_room(2).with_attempts(1));
    let _: Held = hold(&mut e, "a", body(5, THREE));
    let before = e.w.server.requests();
    assert!(e.want("a", 2, 1).is_ok() && confirm(&mut e, "a", 2).is_ok());
    assert_eq!(e.fills.queued(), 1);
    assert!(e.w.store.forget(&mut e.w.x, path));
    let changed = Outcome::Failed(Failure::Changed);
    assert_eq!(e.settle(), [(1, changed), (2, changed)]);
    assert_eq!(e.w.server.requests(), before + 1, "the block's alone");
    assert_eq!(e.fills.counts().confirms(), 0);
    // Nor is a question of a version the path is not at, or of no path.
    assert_eq!(
        confirm_at(&mut e, "a", held.version, 3),
        Err(FillError::Stale)
    );
    assert_eq!(
        confirm_at(&mut e, "nope", held.version, 4),
        Err(FillError::Stale)
    );
    assert_eq!((e.fills.in_flight(), e.fills.waiting()), (0, 0));
}

#[test]
fn another_object_the_store_cannot_keep_is_forgotten() {
    let mut d = drive();
    let held = hold(&mut d, "a", body(6, THREE));
    let free = d.free_chunks();
    // An ETag longer than the store keeps: the version it knows is not
    // the object, and the object is none it can hold.
    let long = format!("\"{}\"", "e".repeat(ETAG_MOST - 1));
    d.w.server
        .script(Behavior::Raw(raw("200 OK", long.as_bytes(), Some(5))));
    assert!(confirm(&mut d, "a", 1).is_ok());
    assert_eq!(d.settle(), failed(1, Failure::Unkept));
    assert_eq!((object(&d, "a"), d.w.store.paths()), (None, 0));
    assert_eq!(d.cached(held.version, 0, WHOLE_CHECK), None);
    assert_eq!(d.free_chunks(), free + 2);
    assert_eq!(d.fills.counts().unkept(), 1);
}

/// Enough of a block to tell it is there.
const WHOLE_CHECK: usize = 16;

#[test]
fn on_a_network_that_resets_a_question_confirms_or_fails_and_forgets_nothing() {
    let faults = Faults::NONE
        .with_reset(200_000)
        .with_short_send(200_000)
        .with_partial_recv(200_000)
        .with_delay(200_000);
    let (mut filled, mut lost) = (0, 0);
    for seed in 0..24 {
        let sizes = FillSizes::new(8, 128).with_attempts(1);
        let mut d = Drive::on(World::new(seed, Faults::NONE, 8), sizes);
        let held = hold(&mut d, "a", body(7, THREE));
        d.w.io.set_faults(faults);
        for tag in 0..4 {
            assert!(confirm(&mut d, "a", tag).is_ok());
            let answers = d.settle();
            match answers[..] {
                [(_, Outcome::Filled)] => filled += 1,
                [(_, Outcome::Failed(Failure::Transport))] => lost += 1,
                _ => panic!("seed {seed}: {answers:?}"),
            }
            // Confirmed or not, the version and its blocks stay.
            assert_eq!(d.version("a"), Some(held.version), "seed {seed}");
            assert_eq!(d.w.store.memory_blocks(), 2, "seed {seed}");
        }
    }
    assert!(filled > 10 && lost > 3, "{filled} confirmed, {lost} lost");
}
