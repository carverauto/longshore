// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The seeded handshake: the same seed gives the same bytes on the wire,
//! another seed other bytes, and either way a handshake that completes.

use longshore_common::io::alloc_guard::Guard;
use longshore_tls::handshake::{ClientSetup, Handshake, ServerSetup};
use longshore_tls::record::Direction;
use longshore_tls::seeded::{seed, CERT, KEY, NAME};

#[global_allocator]
static ALLOC: Guard = Guard;

/// Every byte each side sent, in order, in a handshake run from `s`.
#[cfg(test)]
fn handshake(s: u64) -> (Vec<u8>, Vec<u8>) {
    seed(s);
    let cs = ClientSetup::seeded(&[CERT]).unwrap();
    let ss = ServerSetup::seeded(&[CERT], KEY).unwrap();
    let (mut c, mut srv) = (
        Handshake::client(&cs, NAME).unwrap(),
        Handshake::server(&ss).unwrap(),
    );
    let (mut from_client, mut from_server) = (Vec::new(), Vec::new());
    let (mut to_server, mut to_client) = (0usize, 0usize);
    let mut buf = vec![0u8; 65536];
    for _ in 0..100 {
        let wrote = c.write(&mut buf);
        from_client.extend_from_slice(&buf[..wrote]);
        let answered = srv.write(&mut buf);
        from_server.extend_from_slice(&buf[..answered]);
        to_server += srv.read(&from_client[to_server..]).unwrap();
        to_client += c.read(&from_server[to_client..]).unwrap();
        if c.is_done() && srv.is_done() && to_server == from_client.len() {
            let (mut tx, mut rx) = (Direction::new(), Direction::new());
            c.finish(&mut tx, &mut rx).unwrap();
            srv.finish(&mut tx, &mut rx).unwrap();
            return (from_client, from_server);
        }
    }
    panic!("the seeded handshake did not finish");
}

#[test]
fn the_same_seed_gives_the_same_handshake() {
    let first = handshake(7);
    // Other draws on the thread in between change nothing: the seed does.
    let _: (Vec<u8>, Vec<u8>) = handshake(8);
    assert_eq!(first, handshake(7));
    assert!(first.0.len() > 100 && first.1.len() > 100, "{first:?}");
}

#[test]
fn two_seeds_give_two_handshakes() {
    let (a, b) = (handshake(1), handshake(2));
    assert_ne!(a.0, b.0, "the client's hellos");
    assert_ne!(a.1, b.1, "the server's flights");
}
