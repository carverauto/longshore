// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What goes wrong over TLS: a client that stops reading in the middle of
//! a body, closed at the bound with every chunk let go of; short sends,
//! partial receives and delays, under which every answer is still the
//! one sent in the clear; handshakes that fail, each closing only its own
//! connection; a stop while clients are mid-handshake and mid-body.

use crate::front::{body, get, Plan, BLOCK};
use crate::peer::End;
use crate::rig::MS;
use crate::serving::{ask, both, exchange};
use crate::stage::{identity, Stage};
use longshore_common::io::Io;
use longshore_common::sim::Faults;

#[test]
fn a_client_that_stops_reading_over_tls_is_closed_at_the_bound_and_its_chunks_let_go() {
    let len = 4 * BLOCK as usize;
    let bytes = body(2, len);
    let mut s = Stage::new(Plan::new(2, 8), true);
    let _: String = s.put("long", &bytes);
    s.start_stalling(0, &get("long", ""), 1_000);
    // Long enough for the body to fill what the network holds, not for
    // the bound.
    s.wait(300 * MS);
    assert!(s.clients[0].stalled());
    assert_eq!(s.cache.open(), 1, "still being answered");
    assert!(s.cache.counts().body_bytes() < len as u64);
    let start = s.io.now_ns();
    for _ in 0..1_000 {
        if s.cache.open() == 0 {
            break;
        }
        s.step();
    }
    assert_eq!(s.broken, None);
    assert_eq!(s.cache.open(), 0, "closed");
    let waited = s.io.now_ns() - start;
    assert!((1_000 * MS..3_000 * MS).contains(&waited), "{waited} ns");
    let ended = s.cache.counts();
    assert_eq!((ended.timed_out(), ended.cut(), ended.reads()), (1, 1, 0));
    // Another client reads the same, whole.
    ask(&mut s, 1, &get("long", ""));
    assert!(s.received(1).ends_with(&bytes));
    assert!(s.let_go(&["long"]), "every chunk either held let go of");
}

#[test]
fn under_short_sends_partial_receives_and_delays_every_answer_is_the_one_in_the_clear() {
    let faults = Faults::NONE
        .with_short_send(300_000)
        .with_partial_recv(300_000)
        .with_delay(200_000);
    let bytes = body(6, 2 * BLOCK as usize + 77);
    let requests = [
        get("obj", ""),
        get("obj", "Range: bytes=1000-80000\r\n"),
        get("obj", ""),
    ]
    .concat();
    let scenario = |s: &mut Stage| {
        let _: String = s.put("obj", &bytes);
        ask(s, 0, &get("obj", ""));
        ask(s, 1, &requests);
        assert!(s.let_go(&["obj"]));
    };
    let (want, _) = both(Plan::new(2, 8), scenario);
    for seed in 0..12 {
        let plan = Plan {
            seed,
            faults,
            ..Plan::new(2, 8)
        };
        let (got, counts) = both(plan, scenario);
        assert_eq!(got, want, "seed {seed}");
        assert_eq!(counts[1].handshakes(), 2, "seed {seed}");
    }
}

#[test]
fn a_handshake_that_fails_closes_only_its_own_connection() {
    let bytes = body(8, BLOCK as usize + 5);
    let mut s = Stage::new(Plan::new(3, 8), true);
    let etag = s.put("obj", &bytes);
    // One speaks HTTP in the clear to the TLS port; one trusts another
    // certificate and gives up on the cache's.
    s.clients[0] = s.plain_client(0);
    let other = identity();
    s.clients[1] = s.tls_client(1, &[&other.cert]);
    let request = get("obj", "");
    let want = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nLast-Modified: Wed, 21 Oct 2015 07:28:00 GMT\r\n\r\n",
        bytes.len()
    )
    .len()
        + bytes.len();
    s.start(0, &request, want);
    s.start(1, &request, want);
    s.start(2, &request, want);
    s.run(20_000);
    assert_eq!(
        s.clients[0].end(),
        Some(End::Finished),
        "closed, unanswered"
    );
    assert_eq!(s.received(0), b"");
    assert!(matches!(s.clients[1].end(), Some(End::Failed(_))));
    assert_eq!(s.clients[2].end(), Some(End::Whole));
    assert!(s.received(2).ends_with(&bytes));
    let counts = s.cache.counts();
    assert_eq!((counts.handshakes(), counts.tls_failed()), (1, 2));
    assert_eq!((counts.requests(), counts.reads()), (1, 1));
    assert_eq!(s.cache.open(), 0);
    assert!(s.let_go(&["obj"]));
}

#[test]
fn a_client_that_never_finishes_its_handshake_is_closed_at_the_head_bound() {
    let mut s = Stage::new(Plan::new(1, 2), true);
    // A plain client that sends the start of a record and nothing more.
    s.clients[0] = s.plain_client(0);
    s.start(0, &[0x16, 0x03, 0x01, 0x00, 0x40, 0x01], 1_000);
    s.wait(1_500 * MS);
    assert_eq!(s.cache.open(), 1, "within the bound");
    s.wait(1_000 * MS);
    assert_eq!(s.cache.open(), 0, "past it");
    assert_eq!(s.clients[0].end(), Some(End::Finished));
    let counts = s.cache.counts();
    assert_eq!((counts.timed_out(), counts.handshakes()), (1, 0));
}

#[test]
fn a_stop_over_tls_ends_every_connection_and_lets_everything_go() {
    let bytes = body(1, 3 * BLOCK as usize);
    let mut s = Stage::new(Plan::new(2, 8), true);
    let _: String = s.put("obj", &bytes);
    exchange(&mut s, 0, &get("obj", ""), 64);
    s.start_stalling(1, &get("obj", ""), 100);
    s.wait(100 * MS);
    assert_eq!(s.cache.open(), 1);
    s.cache.stop(&mut s.io);
    let mut stopped = false;
    for _ in 0..5_000 {
        s.step();
        assert_eq!(s.broken, None);
        if s.cache.next_event() == Some(longshore_s3_cache::Event::Stopped) {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "stopped");
    assert_eq!(s.cache.open(), 0);
    assert!(s.let_go(&["obj"]));
}
