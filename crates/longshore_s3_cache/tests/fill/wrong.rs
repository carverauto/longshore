// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Answers that are not the block, and fetches with no answer: nothing
//! is entered, the chunk is free again, everyone who waited is told
//! why, and the next request fetches anew.

use super::drive::{Drive, WHOLE};
use super::origin::{body, MS, REQUEST_TIMEOUT_NS};
use longshore_common::io::Io;
use longshore_http_client::server::Behavior;
use longshore_s3_cache::fill::{Failure, FillSizes, Outcome};
use longshore_s3_cache::store::{Path, Version};

/// Two blocks and a tail of a hundred bytes.
const SIZE: usize = 2 * WHOLE + 100;
const A: Path<'static> = Path::new(0, b"a");

/// Fills that send the origin one request a fetch, beside an object at
/// `a` the cache knows: its version and its bytes.
fn once(sizes: FillSizes) -> (Drive, Version, Vec<u8>) {
    let (mut d, bytes) = (Drive::new(8, sizes.with_attempts(1)), body(1, SIZE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    (d, version, bytes)
}

/// The tail of `a` is wanted by two requests while the origin answers
/// its next request as `scripted`: both are told `failure`, nothing is
/// entered and no chunk is kept; then the block is fetched anew.
fn refused(scripted: Behavior, failure: Failure) -> Drive {
    let (mut d, version, bytes) = once(FillSizes::new(8, 16));
    let free = d.free_chunks();
    d.w.server.script(scripted);
    assert!(d.want("a", 2, 1).is_ok());
    assert!(d.want("a", 2, 2).is_ok());
    let failed = Outcome::Failed(failure);
    assert_eq!(d.settle(), [(1, failed), (2, failed)]);
    assert_eq!(d.cached(version, 2, 100), None);
    assert_eq!((d.w.store.memory_blocks(), d.free_chunks()), (0, free));
    // The object is what it was: the path is known as before.
    assert_eq!(d.version("a"), Some(version));
    assert!(d.want("a", 2, 3).is_ok());
    assert_eq!(d.settle(), [(3, Outcome::Filled)]);
    assert_eq!(d.cached(version, 2, 100).unwrap(), bytes[2 * WHOLE..]);
    d
}

/// A 206 about `a` with this `Content-Range` and a body of `len` bytes.
fn partial(range: &str, len: usize) -> Behavior {
    let mut answer =
        format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {range}\r\nContent-Length: {len}\r\n\r\n")
            .into_bytes();
    answer.extend_from_slice(&body(9, len));
    Behavior::Raw(Box::leak(answer.into_boxed_slice()))
}

#[test]
fn another_range_is_not_entered() {
    let (first, last) = (2 * WHOLE, SIZE - 1);
    // A hundred bytes, as asked, from one byte further on.
    let shifted = format!("{}-{}/{}", first + 1, last + 1, SIZE + 1);
    let moved = refused(partial(&shifted, 100), Failure::Body);
    assert_eq!(moved.fills.counts().wrong(), 1);
    // The range asked, of an object of another size.
    let _: Drive = refused(
        partial(&format!("{first}-{last}/{}", SIZE + 1), 100),
        Failure::Body,
    );
    // And the range asked is the block: the answers above lacked only
    // that.
    let (mut d, version, _) = once(FillSizes::new(8, 16));
    d.w.server
        .script(partial(&format!("{first}-{last}/{SIZE}"), 100));
    assert!(d.want("a", 2, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    assert_eq!(d.cached(version, 2, 100).unwrap(), body(9, 100));
}

#[test]
fn a_short_body_is_not_entered() {
    let first = 2 * WHOLE;
    // Fewer bytes than the block has, and said so.
    let short = format!("{first}-{}/{SIZE}", first + 49);
    let _: Drive = refused(partial(&short, 50), Failure::Body);
}

#[test]
fn a_body_cut_off_is_no_answer() {
    // An object of one block, whose body ends before its length.
    let (mut d, _, _) = once(FillSizes::new(8, 16));
    let bytes = body(3, 900);
    let _: Vec<u8> = d.w.put("b", &bytes);
    let (version, free) = (d.learn("b"), d.free_chunks());
    d.w.server.script(Behavior::TruncateBody);
    assert!(d.want("b", 0, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Failed(Failure::Transport))]);
    assert_eq!((d.cached(version, 0, 900), d.free_chunks()), (None, free));
    assert_eq!(d.fills.counts().lost(), 1);
    assert!(d.want("b", 0, 2).is_ok());
    assert_eq!(d.settle(), [(2, Outcome::Filled)]);
    assert_eq!(d.cached(version, 0, 900).unwrap(), bytes);
}

#[test]
fn the_whole_object_for_a_range_is_not_entered() {
    let _: Drive = refused(Behavior::StatusWithBody(200, 100), Failure::Body);
}

#[test]
fn a_status_is_told_as_the_origin_said_it() {
    let d = refused(Behavior::Status(403), Failure::Origin(403));
    assert_eq!(d.fills.counts().refused(), 1);
    let _: Drive = refused(Behavior::Status(503), Failure::Origin(503));
    let _: Drive = refused(Behavior::Status(416), Failure::Origin(416));
}

#[test]
fn a_fetch_is_sent_again_while_the_fills_allow_it() {
    let (mut d, bytes) = (Drive::new(8, FillSizes::new(8, 16)), body(2, SIZE));
    let _: Vec<u8> = d.w.put("a", &bytes);
    let version = d.learn("a");
    let before = d.w.server.requests();
    d.w.server.script(Behavior::Status(503));
    assert!(d.want("a", 0, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    assert_eq!(d.w.server.requests(), before + 2);
    assert_eq!(d.cached(version, 0, WHOLE).unwrap(), bytes[..WHOLE]);
}

#[test]
fn a_fetch_with_no_answer_is_lost() {
    let d = refused(Behavior::CloseBeforeResponse, Failure::Transport);
    assert_eq!(d.fills.counts().lost(), 1);
}

#[test]
fn a_fetch_is_given_up_at_its_deadline() {
    let (mut d, version, _) = once(FillSizes::new(8, 16).with_within_ns(50 * MS));
    let (free, asked) = (d.free_chunks(), d.w.io.now_ns());
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Failed(Failure::Transport))]);
    // At the fills' deadline, long before the client's own.
    let took = d.w.io.now_ns() - asked;
    assert!((50 * MS..REQUEST_TIMEOUT_NS / 2).contains(&took), "{took}");
    assert_eq!((d.cached(version, 0, WHOLE), d.free_chunks()), (None, free));
}

#[test]
fn a_fetch_without_a_deadline_waits_for_the_client() {
    let (mut d, _, _) = once(FillSizes::new(8, 16));
    let asked = d.w.io.now_ns();
    d.w.server.script(Behavior::Stall);
    assert!(d.want("a", 0, 1).is_ok());
    assert_eq!(d.settle(), [(1, Outcome::Failed(Failure::Transport))]);
    assert!(d.w.io.now_ns() - asked >= REQUEST_TIMEOUT_NS);
}

#[test]
fn a_block_that_came_meanwhile_is_there() {
    let (mut d, version, bytes) = once(FillSizes::new(8, 16));
    assert!(d.want("a", 0, 1).is_ok());
    // While the fetch runs the block is entered from elsewhere.
    let chunk = d.w.store.take(&mut d.w.x).unwrap();
    d.w.io.buf(chunk.buf())[..WHOLE].copy_from_slice(&bytes[..WHOLE]);
    d.w.store
        .insert(&mut d.w.x, A, (version, 0), chunk)
        .unwrap();
    assert!(!d.w.store.release(&mut d.w.x, chunk));
    let free = d.free_chunks();
    // The fetch finds it there: its own chunk is free again.
    assert_eq!(d.settle(), [(1, Outcome::Filled)]);
    assert_eq!((d.w.store.memory_blocks(), d.free_chunks()), (1, free + 1));
    assert_eq!(d.cached(version, 0, WHOLE).unwrap(), bytes[..WHOLE]);
}

#[test]
fn a_block_the_store_does_not_keep_is_told_so() {
    let (mut d, version, _) = once(FillSizes::new(8, 16));
    assert!(d.want("a", 0, 1).is_ok());
    // The chunk the fetch lands in comes to hold another block: the
    // store takes none more into it.
    let chunk = d.fills.held().next().unwrap();
    d.w.store
        .insert(&mut d.w.x, A, (version, 1), chunk)
        .unwrap();
    assert_eq!(d.settle(), [(1, Outcome::Failed(Failure::Unkept))]);
    assert_eq!(d.cached(version, 0, WHOLE), None);
    assert_eq!(d.fills.counts().unkept(), 1);
}
