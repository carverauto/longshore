// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An object that changes or goes away behind the cache: every fetch
//! names the version it is of, the origin's refusal makes the cache
//! forget the path and all it holds of it, and no block of one version
//! is ever entered under another.

use super::drive::{Drive, WHOLE};
use super::origin::body;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillSizes, Outcome};
use longshore_s3_cache::store::{Path, Version};

/// Two blocks and a tail of a hundred bytes.
const SIZE: usize = 2 * WHOLE + 100;
const A: Path<'static> = Path::new(0, b"a");
const CHANGED: Outcome = Outcome::Failed(Failure::Changed);
const GONE: Outcome = Outcome::Failed(Failure::Origin(404));

fn drive() -> Drive {
    Drive::new(8, FillSizes::new(8, 16))
}

/// An object at `a` that the cache knows, with its first block cached:
/// its version and its bytes.
fn known(d: &mut Drive, seed: u8) -> (Version, Vec<u8>) {
    let bytes = body(seed, SIZE);
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    assert!(d.want("a", 0, 0).is_ok());
    assert_eq!(d.settle(), [(0, Outcome::Filled)]);
    (version, bytes)
}

/// The store learns, from elsewhere, that `a` is another object now.
fn relearn(d: &mut Drive) -> Version {
    let other = (&b"\"another\""[..], SIZE as u64);
    d.w.store.learn(&mut d.w.x, A, other, 0).expect("learned")
}

#[test]
fn a_changed_object_is_forgotten_and_read_anew() {
    let mut d = drive();
    let (old, _) = known(&mut d, 1);
    let free = d.free_chunks();
    let new_bytes = body(2, SIZE);
    let _: Vec<u8> = d.w.put("a", &new_bytes);
    // The cache still serves what it has: only a fetch finds out.
    assert_eq!(d.version("a"), Some(old));
    assert!(d.want("a", 1, 7).is_ok());
    assert_eq!(d.settle(), [(7, CHANGED)]);
    // The path is forgotten, and with it the block of the old version.
    assert_eq!(d.w.store.known(A), None);
    assert_eq!(d.cached(old, 0, WHOLE), None);
    assert_eq!((d.w.store.memory_blocks(), d.free_chunks()), (0, free + 1));
    assert_eq!(d.fills.counts().changed(), 1);
    // The request starts over against the object as it is now.
    let new = d.learn("a");
    assert_ne!(new, old);
    assert!(d.want("a", 1, 8).is_ok());
    assert_eq!(d.settle(), [(8, Outcome::Filled)]);
    assert_eq!(
        d.cached(new, 1, WHOLE).unwrap(),
        new_bytes[WHOLE..2 * WHOLE]
    );
    assert_eq!(d.cached(old, 1, WHOLE), None);
}

#[test]
fn every_fetch_of_a_changed_object_is_refused() {
    let mut d = drive();
    let (old, _) = known(&mut d, 3);
    let _: Vec<u8> = d.w.put("a", &body(4, SIZE));
    let before = d.w.server.requests();
    assert!(d.want("a", 1, 1).is_ok());
    assert!(d.want("a", 2, 2).is_ok());
    assert!(d.want("a", 1, 3).is_ok());
    let mut answers = d.settle();
    answers.sort_unstable_by_key(|(tag, _)| *tag);
    assert_eq!(answers, [(1, CHANGED), (2, CHANGED), (3, CHANGED)]);
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!((d.w.store.known(A), d.w.store.memory_blocks()), (None, 0));
    assert_eq!(d.cached(old, 0, WHOLE), None);
    assert_eq!(d.fills.counts().changed(), 2);
}

#[test]
fn a_fetch_that_outlived_its_version_enters_nothing() {
    let mut d = drive();
    let (old, _) = known(&mut d, 5);
    let free = d.free_chunks();
    assert!(d.want("a", 1, 1).is_ok());
    // While the fetch runs the cache learns another version. The origin
    // still answers with the block that was asked for.
    let new = relearn(&mut d);
    assert_eq!(d.settle(), [(1, CHANGED)]);
    // It is entered under neither version, and the path stays as it was
    // learned.
    assert_eq!(d.version("a"), Some(new));
    assert_eq!(
        (d.cached(old, 1, WHOLE), d.cached(new, 1, WHOLE)),
        (None, None)
    );
    assert_eq!((d.w.store.memory_blocks(), d.free_chunks()), (0, free + 1));
}

#[test]
fn a_refusal_of_a_version_the_cache_left_forgets_nothing() {
    let mut d = drive();
    let _: (Version, Vec<u8>) = known(&mut d, 6);
    let _: Vec<u8> = d.w.put("a", &body(7, SIZE));
    assert!(d.want("a", 1, 1).is_ok());
    let new = relearn(&mut d);
    // The origin refuses the old version: the cache knows a newer one
    // already, and keeps it.
    assert_eq!(d.settle(), [(1, CHANGED)]);
    assert_eq!(d.version("a"), Some(new));
}

#[test]
fn an_object_that_is_gone_is_forgotten() {
    let mut d = drive();
    let (old, _) = known(&mut d, 8);
    d.w.erase("a");
    assert!(d.want("a", 1, 1).is_ok());
    assert!(d.want("a", 1, 2).is_ok());
    assert_eq!(d.settle(), [(1, GONE), (2, GONE)]);
    assert_eq!((d.w.store.known(A), d.w.store.memory_blocks()), (None, 0));
    assert_eq!(d.cached(old, 0, WHOLE), None);
    assert_eq!(d.fills.counts().refused(), 1);
}

#[test]
fn an_object_gone_for_a_version_the_cache_left_forgets_nothing() {
    let mut d = drive();
    let _: (Version, Vec<u8>) = known(&mut d, 9);
    d.w.erase("a");
    assert!(d.want("a", 1, 1).is_ok());
    let new = relearn(&mut d);
    // What the cache knows now may be there: the request starts over.
    assert_eq!(d.settle(), [(1, CHANGED)]);
    assert_eq!(d.version("a"), Some(new));
    // Of the version it knows, a 404 is the origin's answer.
    assert!(d.want("a", 1, 2).is_ok());
    assert_eq!(d.settle(), [(2, GONE)]);
    assert_eq!(d.w.store.known(A), None);
}

/// An answer to a fetch of the tail of `a`: its hundred bytes, as of
/// the object `etag` names.
fn tail(etag: &[u8], bytes: &[u8]) -> Behavior {
    let (first, last) = (2 * WHOLE, SIZE - 1);
    let mut answer = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {first}-{last}/{SIZE}\r\n\
         Content-Length: 100\r\nETag: {}\r\n\r\n",
        core::str::from_utf8(etag).unwrap()
    )
    .into_bytes();
    answer.extend_from_slice(bytes);
    Behavior::Raw(Box::leak(answer.into_boxed_slice()))
}

#[test]
fn an_origin_that_ignores_the_precondition_is_caught_by_its_etag() {
    let mut d = drive();
    let bytes = body(10, SIZE);
    let etag = d.w.put("a", &bytes);
    let old = d.learn("a");
    let other = body(11, 100);
    // The range asked, of the length asked: but of another object.
    d.w.server.script(tail(b"\"another\"", &other));
    assert!(d.want("a", 2, 1).is_ok());
    assert_eq!(d.settle(), [(1, CHANGED)]);
    assert_eq!(d.w.store.known(A), None);
    assert_eq!(d.cached(old, 2, 100), None);
    // The same answer about the object the fetch named is the block.
    let again = d.learn("a");
    d.w.server.script(tail(&etag, &other));
    assert!(d.want("a", 2, 2).is_ok());
    assert_eq!(d.settle(), [(2, Outcome::Filled)]);
    assert_eq!(d.cached(again, 2, 100).unwrap(), other);
}
