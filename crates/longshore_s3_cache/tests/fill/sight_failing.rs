// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! First sights that teach the store nothing: no object there, a status
//! that is no success, an answer that names no object, no answer at
//! all, and an object the store cannot keep. Each is reported as it is,
//! and only the answer that no object is there makes the store forget.

use super::drive::{Drive, WHOLE};
use super::origin::{body, BLOCK, MS, REQUEST_TIMEOUT_NS};
use super::sighting::{confirmed, object};
use longshore_common::io::Io;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillSizes, Outcome};
use longshore_s3_cache::store::{StoreSizes, Version, ETAG_MOST};

/// Fills that send the origin one request a fetch, their tokens moved.
fn sizes() -> FillSizes {
    FillSizes::new(8, 128).with_attempts(1).with_token_base(500)
}

fn once() -> Drive {
    Drive::new(8, sizes())
}

fn failed(tag: u64, why: Failure) -> [(u64, Outcome); 1] {
    [(tag, Outcome::Failed(why))]
}

/// A head that answers 200 with an ETag of `etag` bytes, quotes
/// included, and a length of five.
fn head_with_etag(etag: usize) -> &'static [u8] {
    let name = "e".repeat(etag - 2);
    let head = format!("HTTP/1.1 200 OK\r\nETag: \"{name}\"\r\nContent-Length: 5\r\n\r\n");
    Box::leak(head.into_bytes().into_boxed_slice())
}

/// The object at `a` learned, and its first block cached: its version,
/// its ETag and when it was confirmed.
fn known(d: &mut Drive) -> (Version, Vec<u8>, u64) {
    let etag = d.w.put("a", &body(1, WHOLE + 100));
    let version = d.learn("a");
    assert!(d.want("a", 0, 0).is_ok());
    assert_eq!(d.settle(), [(0, Outcome::Filled)]);
    (version, etag, confirmed(d, "a"))
}

/// The store knows the object at `a` as [`known`] left it.
fn kept(d: &mut Drive, (version, etag, at): &(Version, Vec<u8>, u64)) {
    assert_eq!(d.version("a"), Some(*version));
    assert_eq!(object(d, "a"), Some((etag.clone(), (WHOLE + 100) as u64)));
    assert_eq!(confirmed(d, "a"), *at, "nothing confirmed it");
    assert_eq!(d.cached(*version, 0, WHOLE).unwrap(), body(1, WHOLE));
    assert_eq!(d.w.store.memory_blocks(), 1);
}

#[test]
fn a_missing_object_is_refused_and_nothing_is_learned() {
    let mut d = once();
    let (free, before) = (d.free_chunks(), d.w.server.requests());
    assert!(d.sight("nope", 1).is_ok() && d.sight("nope", 2).is_ok());
    let missing = Outcome::Failed(Failure::Origin(404));
    assert_eq!(d.settle(), [(1, missing), (2, missing)]);
    assert_eq!(d.w.server.requests(), before + 1);
    assert_eq!((object(&d, "nope"), d.w.store.paths()), (None, 0));
    assert_eq!(d.free_chunks(), free);
    let counts = d.fills.counts();
    assert_eq!(
        (counts.sights(), counts.refused(), counts.filled()),
        (1, 1, 0)
    );
}

#[test]
fn an_object_erased_at_the_origin_is_forgotten_with_its_blocks() {
    let mut d = once();
    let was = known(&mut d);
    let free = d.free_chunks();
    d.w.erase("a");
    // Until it looks again, the store knows what it was told.
    kept(&mut d, &was);
    assert!(d.sight("a", 1).is_ok());
    assert_eq!(d.settle(), failed(1, Failure::Origin(404)));
    assert_eq!((object(&d, "a"), d.w.store.paths()), (None, 0));
    assert_eq!(d.cached(was.0, 0, WHOLE), None);
    assert_eq!((d.w.store.memory_blocks(), d.free_chunks()), (0, free + 1));
    assert_eq!(d.fills.counts().refused(), 1);
}

#[test]
fn an_answer_without_an_etag_names_no_object() {
    let mut d = once();
    let _: Vec<u8> = d.w.put("b", &body(2, 5));
    let was = known(&mut d);
    let before = d.w.server.requests();
    for (tag, key) in [(1, "a"), (2, "b")] {
        d.w.server.script(Behavior::Raw(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n",
        ));
        assert!(d.sight(key, tag).is_ok());
        assert_eq!(d.settle(), failed(tag, Failure::Body));
    }
    assert_eq!(d.w.server.requests(), before + 2);
    // Nothing learned of the one, and nothing changed of the other.
    assert_eq!((object(&d, "b"), d.w.store.paths()), (None, 1));
    kept(&mut d, &was);
    let counts = d.fills.counts();
    assert_eq!((counts.wrong(), counts.filled()), (2, 2));
}

#[test]
fn an_answer_without_a_length_names_no_object() {
    let mut d = once();
    let _: Vec<u8> = d.w.put("b", &body(2, 5));
    let before = d.w.server.requests();
    d.w.server
        .script(Behavior::Raw(b"HTTP/1.1 200 OK\r\nETag: \"abc\"\r\n\r\n"));
    assert!(d.sight("b", 1).is_ok());
    assert_eq!(d.settle(), failed(1, Failure::Body));
    // Nor does a success that is not the one an object is answered with.
    d.w.server.script(Behavior::Status(204));
    assert!(d.sight("b", 2).is_ok());
    assert_eq!(d.settle(), failed(2, Failure::Body));
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!((object(&d, "b"), d.fills.counts().wrong()), (None, 2));
}

#[test]
fn a_status_that_is_no_success_is_reported_as_it_is() {
    let mut d = once();
    let was = known(&mut d);
    let before = d.w.server.requests();
    for (tag, status) in [(1, 403), (2, 503), (3, 500), (4, 301)] {
        d.w.server.script(Behavior::Status(status));
        assert!(d.sight("a", tag).is_ok());
        assert_eq!(d.settle(), failed(tag, Failure::Origin(status)));
        // The origin did not say the object is gone: it is still known.
        kept(&mut d, &was);
    }
    assert_eq!(d.w.server.requests(), before + 4, "one request each");
    let counts = d.fills.counts();
    assert_eq!((counts.sights(), counts.refused()), (5, 4));
}

#[test]
fn a_refusal_worth_asking_again_is_asked_again_while_attempts_remain() {
    let mut d = Drive::new(8, FillSizes::new(8, 128));
    let etag = d.w.put("a", &body(3, 400));
    let before = d.w.server.requests();
    d.w.server.script(Behavior::Status(503));
    assert!(d.sight("a", 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(object(&d, "a"), Some((etag, 400)));
    let counts = d.fills.counts();
    assert_eq!(
        (counts.sights(), counts.filled(), counts.refused()),
        (1, 1, 0)
    );
}

#[test]
fn a_sight_that_gets_no_answer_is_lost() {
    let mut d = once();
    let was = known(&mut d);
    let _: Vec<u8> = d.w.put("b", &body(2, 5));
    let before = d.w.server.requests();
    for (tag, key) in [(1, "a"), (2, "b")] {
        d.w.server.script(Behavior::CloseBeforeResponse);
        assert!(d.sight(key, tag).is_ok());
        assert_eq!(d.settle(), failed(tag, Failure::Transport));
    }
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(object(&d, "b"), None);
    kept(&mut d, &was);
    assert_eq!(d.fills.counts().lost(), 2);
}

#[test]
fn a_sight_is_given_up_when_its_time_is_over() {
    let within = 50 * MS;
    let mut d = Drive::new(8, FillSizes::new(8, 128).with_within_ns(within));
    let was = known(&mut d);
    let (asked, before) = (d.w.io.now_ns(), d.w.server.requests());
    d.w.server.script(Behavior::Stall);
    assert!(d.sight("a", 1).is_ok());
    assert_eq!(d.settle(), failed(1, Failure::Transport));
    // At its own deadline, long before the client would give the
    // request up, and with no second request.
    let took = d.w.io.now_ns() - asked;
    assert!(took >= within && took < 2 * within, "{took}");
    assert!(took < REQUEST_TIMEOUT_NS / 4);
    assert_eq!(d.w.server.requests(), before + 1);
    kept(&mut d, &was);
    assert_eq!(d.fills.counts().lost(), 1);
    // The next one is asked, and answered.
    assert!(d.sight("a", 2).is_ok());
    assert_eq!(d.settle(), [(2, Outcome::Filled)]);
    assert!(confirmed(&d, "a") > was.2);
}

#[test]
fn an_object_whose_key_the_store_does_not_keep_is_unkept() {
    let store = StoreSizes::new(8, 16).with_block(BLOCK).with_key_max(4);
    let mut d = Drive::with_store(store, sizes());
    let _: Vec<u8> = d.w.put("longer", &body(4, 300));
    let etag = d.w.put("four", &body(5, 200));
    let before = d.w.server.requests();
    assert!(d.sight("longer", 1).is_ok());
    assert_eq!(d.settle(), failed(1, Failure::Unkept));
    assert_eq!(d.w.server.requests(), before + 1, "the origin was asked");
    assert_eq!((object(&d, "longer"), d.w.store.paths()), (None, 0));
    let counts = d.fills.counts();
    assert_eq!((counts.unkept(), counts.filled()), (1, 0));
    // A key as long as the store keeps is learned.
    assert!(d.sight("four", 2).is_ok());
    assert_eq!(d.settle(), [(2, Outcome::Filled)]);
    assert_eq!(object(&d, "four"), Some((etag, 200)));
}

#[test]
fn an_etag_longer_than_the_store_keeps_is_unkept() {
    let mut d = once();
    let _: Vec<u8> = d.w.put("b", &body(6, 5));
    d.w.server
        .script(Behavior::Raw(head_with_etag(ETAG_MOST + 1)));
    assert!(d.sight("b", 1).is_ok());
    assert_eq!(d.settle(), failed(1, Failure::Unkept));
    assert_eq!((object(&d, "b"), d.fills.counts().unkept()), (None, 1));
    // The longest one it keeps is learned, whole.
    let head = head_with_etag(ETAG_MOST);
    d.w.server.script(Behavior::Raw(head));
    assert!(d.sight("b", 2).is_ok());
    assert_eq!(d.settle(), [(2, Outcome::Filled)]);
    let from = b"HTTP/1.1 200 OK\r\nETag: ".len();
    let etag = head[from..from + ETAG_MOST].to_vec();
    assert_eq!(object(&d, "b"), Some((etag, 5)));
}
