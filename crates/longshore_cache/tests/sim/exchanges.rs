// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Clients and the cache with nothing going wrong: what each client reads
//! off the wire, and what the cache counted.

use crate::peer::End;
use crate::rig::{Rig, BUSY, GET, GET_CLOSE};
use longshore_common::io::Io;
use longshore_common::sim::Faults;

fn busy_closing() -> String {
    BUSY.replacen(
        "Retry-After: 1\r\n",
        "Retry-After: 1\r\nConnection: close\r\n",
        1,
    )
}

/// Step until the cache holds no connection.
fn until_closed(rig: &mut Rig) {
    for _ in 0..1_000 {
        if rig.cache.open() == 0 {
            return;
        }
        assert!(rig.step());
    }
    panic!("connections left open: {}", rig.cache.open());
}

#[test]
fn a_client_reads_the_caches_refusal_off_the_wire() {
    let mut rig = Rig::seeded(1, Faults::NONE, 1, 2);
    rig.start(0, GET, BUSY.len());
    rig.run(1_000);
    assert_eq!(rig.peers[0].end, Some(End::Whole));
    assert_eq!(String::from_utf8(rig.received(0)).unwrap(), BUSY);
    until_closed(&mut rig);
    let counts = rig.cache.counts();
    assert_eq!((counts.accepted(), counts.closed()), (1, 1));
    assert_eq!((counts.requests(), counts.busy(), counts.bad()), (1, 1, 0));
    assert_eq!((counts.stray(), counts.accept_failed()), (0, 0));
    assert_eq!(rig.unowned, 0);
}

#[test]
fn three_requests_on_one_connection_get_three_answers_in_order() {
    let mut rig = Rig::seeded(2, Faults::NONE, 1, 1);
    let requests = [GET, GET, GET].concat();
    rig.start(0, &requests, 3 * BUSY.len());
    rig.run(1_000);
    assert_eq!(rig.peers[0].end, Some(End::Whole));
    assert_eq!(String::from_utf8(rig.received(0)).unwrap(), BUSY.repeat(3));
    assert_eq!(rig.cache.counts().requests(), 3);
    assert_eq!(rig.cache.counts().accepted(), 1, "on one connection");
}

#[test]
fn a_client_that_asks_to_close_sees_the_cache_finish_the_connection() {
    let mut rig = Rig::seeded(3, Faults::NONE, 1, 1);
    // It waits for more than the cache will send.
    rig.start(0, GET_CLOSE, 4_000);
    rig.run(1_000);
    assert_eq!(rig.peers[0].end, Some(End::Finished));
    assert_eq!(String::from_utf8(rig.received(0)).unwrap(), busy_closing());
    until_closed(&mut rig);
    assert_eq!(rig.cache.counts().closed(), 1);
}

#[test]
fn what_is_not_a_request_is_answered_400_and_the_connection_finished() {
    let mut rig = Rig::seeded(4, Faults::NONE, 1, 1);
    rig.start(0, b"\x16\x03\x01 a TLS hello, say\r\n\r\n", 4_000);
    rig.run(1_000);
    assert_eq!(rig.peers[0].end, Some(End::Finished));
    let answer = String::from_utf8(rig.received(0)).unwrap();
    assert!(
        answer.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{answer}"
    );
    assert!(answer.ends_with("</Error>"), "{answer}");
    assert_eq!(
        (rig.cache.counts().bad(), rig.cache.counts().requests()),
        (1, 0)
    );
}

#[test]
fn more_clients_than_connections_are_all_served_in_turn() {
    let mut rig = Rig::seeded(5, Faults::NONE, 6, 2);
    for i in 0..6 {
        rig.start(i, GET_CLOSE, 4_000);
    }
    rig.run(5_000);
    for i in 0..6 {
        assert_eq!(rig.peers[i].end, Some(End::Finished), "client {i}");
        assert_eq!(String::from_utf8(rig.received(i)).unwrap(), busy_closing());
    }
    until_closed(&mut rig);
    let counts = rig.cache.counts();
    assert_eq!(
        (counts.accepted(), counts.closed(), counts.busy()),
        (6, 6, 6)
    );
}

#[test]
fn the_same_seed_gives_the_same_run() {
    let run = |seed| {
        let faults = Faults::NONE
            .with_short_send(200_000)
            .with_partial_recv(200_000);
        let mut rig = Rig::seeded(seed, faults, 3, 2);
        for i in 0..3 {
            rig.start(i, &[GET, GET].concat(), 2 * BUSY.len());
        }
        rig.run(5_000);
        (rig.io.trace_hash(), rig.io.now_ns(), rig.cache.counts())
    };
    assert_eq!(run(11), run(11));
    assert_eq!(run(12), run(12));
    assert_ne!(run(11).0, run(12).0, "another seed, another run");
}
