// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A request body that arrives in pieces: the server stores it whole, the
//! client tells each piece back once sent, and waits for the next.

#[cfg(test)]
mod common;

use common::*;
use longshore_http_client::client::FEED_MOST;

const PIECE: u32 = 8 * 1024;
const TOKEN: u64 = 7;

/// Start a PUT of `/k` whose body of `len` bytes arrives in pieces.
#[cfg(test)]
fn start_fed(w: &mut World, len: u64) {
    let req = Request::new("PUT", "/k", "objects.test", 0, ADDR)
        .with_body_stream(len)
        .with_response_buf(Some(RX));
    w.client
        .start(&mut w.io, TOKEN, &req)
        .expect("a connection");
}

/// Piece `n`'s bytes.
#[cfg(test)]
fn piece(n: u8) -> Vec<u8> {
    (0..PIECE).map(|i| (i as u8).wrapping_mul(31) ^ n).collect()
}

/// Run until the client counts `n` pieces taken, a second at most.
#[cfg(test)]
fn until_taken(w: &mut World, n: u32) {
    for _ in 0..1000 {
        if w.client.taken(TOKEN).is_some_and(|t| t >= n) {
            return;
        }
        w.settle(1);
    }
    panic!("piece {n} never taken");
}

#[test]
fn a_body_fed_in_pieces_is_stored_whole() {
    let mut w = world(1, Faults::default());
    start_fed(&mut w, 3 * u64::from(PIECE));
    // Nothing fed: the head goes, and the request waits.
    w.settle(5);
    assert_eq!(w.client.taken(TOKEN), Some(0));
    assert!(w.done.is_empty());
    for n in 0..3u8 {
        w.io.buf(TX)[..PIECE as usize].copy_from_slice(&piece(n));
        w.client.feed(&mut w.io, TOKEN, TX, PIECE).expect("fed");
        // The buffer is the caller's again only once the piece is taken.
        if n < 2 {
            until_taken(&mut w, u32::from(n) + 1);
        }
    }
    w.run_until_done(1);
    assert_eq!(w.done[0].result().map(|r| r.status()), Ok(200));
    let whole: Vec<u8> = (0..3).flat_map(piece).collect();
    assert_eq!(w.server.object("/k"), Some(&whole[..]));
    assert_eq!(w.client.taken(TOKEN), None, "the request ended");
}

#[test]
fn what_cannot_be_fed_is_refused_and_changes_nothing() {
    let mut w = world(2, Faults::default());
    let none = w.client.feed(&mut w.io, TOKEN, TX, PIECE);
    assert_eq!(none, Err(Error::BadRequest), "no such request");
    start_fed(&mut w, u64::from(PIECE) * (FEED_MOST as u64 + 1));
    assert_eq!(
        w.client.feed(&mut w.io, TOKEN, TX, 0),
        Err(Error::BadRequest)
    );
    let over = u32::try_from(u64::from(PIECE) * (FEED_MOST as u64 + 2)).unwrap();
    assert_eq!(
        w.client.feed(&mut w.io, TOKEN, TX, over),
        Err(Error::BadRequest)
    );
    // Before the head is sent, every piece waits: one more is too many.
    for _ in 0..FEED_MOST {
        w.client.feed(&mut w.io, TOKEN, TX, PIECE).expect("queued");
    }
    assert_eq!(w.client.feed(&mut w.io, TOKEN, TX, PIECE), Err(Error::Busy));
}

#[test]
fn a_wait_past_the_timeout_ends_the_request() {
    let cfg = client_builder()
        .request_timeout_ns(50 * MS)
        .build()
        .unwrap();
    let mut w = world_with(3, Faults::default(), cfg);
    start_fed(&mut w, 2 * u64::from(PIECE));
    w.io.buf(TX)[..PIECE as usize].copy_from_slice(&piece(0));
    w.client.feed(&mut w.io, TOKEN, TX, PIECE).expect("fed");
    // The second piece never comes.
    w.run_until_done(1);
    assert_eq!(w.done[0].result().map(|r| r.status()), Err(Error::Timeout));
    assert_eq!(
        w.client.feed(&mut w.io, TOKEN, TX, PIECE),
        Err(Error::BadRequest)
    );
    assert_eq!(w.server.object("/k"), None, "nothing stored of half a body");
}
