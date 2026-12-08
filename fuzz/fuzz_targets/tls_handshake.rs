// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! Any bytes as the peer's half of a TLS handshake, to a server and to a
//! client (after its ClientHello), with each provider, fed in pieces of
//! the fuzzer's size and answered through an output of the fuzzer's
//! size. Never a panic; the handshake fails with a typed error that
//! speaks of the peer or keeps waiting, and never completes: no forged
//! peer finishes, and keys are never handed to the record layer. Each
//! read takes whole records of at most the size TLS allows, no more than
//! it was given, and each write fills no more than its room; what the
//! handshake writes is records of that size. Only properties are
//! asserted: nothing here depends on the bytes rustls writes.
//!
//! The first byte says which side, which provider, and whether the
//! peer's bytes are sent as they are or framed as handshake messages in
//! records (`framed`), which reaches the messages' readers sooner.

use libfuzzer_sys::fuzz_target;
use longshore_tls::handshake::{ClientSetup, Handshake, ServerSetup, TlsError};
use longshore_tls::record::{Direction, Provider, HEADER_LEN};
use std::sync::OnceLock;

const NAME: &str = "objects.test";
const PROVIDERS: [Provider; 3] = [Provider::AwsLc, Provider::Ring, Provider::Rustls];
/// The most a record may hold: 2^14 bytes and 256 of expansion.
const BODY_MAX: usize = 16384 + 256;
/// Writes a step is given to empty the handshake's output.
const WRITES: usize = 64 * 1024;

/// A client and a server setup for each provider, the server's with a
/// certificate the client trusts.
struct Setups {
    clients: Vec<ClientSetup>,
    servers: Vec<ServerSetup>,
}

fn setups() -> &'static Setups {
    static SETUPS: OnceLock<Setups> = OnceLock::new();
    SETUPS.get_or_init(|| {
        let id = rcgen::generate_simple_self_signed(vec![NAME.to_string()]).expect("a key");
        let (cert, key) = (id.cert.der().to_vec(), id.signing_key.serialize_der());
        Setups {
            clients: PROVIDERS
                .iter()
                .map(|p| ClientSetup::with_roots_using(*p, &[&cert]).expect("a client setup"))
                .collect(),
            servers: PROVIDERS
                .iter()
                .map(|p| ServerSetup::new_using(*p, &[&cert], &key).expect("a server setup"))
                .collect(),
        }
    })
}

/// The lengths of the records `bytes` holds, whole, from its start; and
/// what is left. Each is a record TLS allows.
fn records(bytes: &[u8]) -> (Vec<usize>, &[u8]) {
    let mut lens = Vec::new();
    let mut rest = bytes;
    while let Some(h) = rest.get(..HEADER_LEN) {
        assert!(
            (20..=23).contains(&h[0]) && h[1] == 3,
            "not a record: {h:?}"
        );
        let len = HEADER_LEN + usize::from(u16::from_be_bytes([h[3], h[4]]));
        assert!(len <= HEADER_LEN + BODY_MAX, "a record of {len} bytes");
        if rest.len() < len {
            break;
        }
        lens.push(len);
        rest = &rest[len..];
    }
    (lens, rest)
}

/// Take what the handshake has to send, through `room` bytes at a time.
fn drain(hs: &mut Handshake, room: usize, sent: &mut Vec<u8>) {
    let mut out = vec![0u8; room];
    for _ in 0..WRITES {
        let n = hs.write(&mut out);
        assert!(n <= room);
        if n == 0 {
            return;
        }
        sent.extend_from_slice(&out[..n]);
    }
    panic!("the handshake writes without end");
}

/// Feed `peer` to `hs` in pieces of `piece` bytes, as they arrive, and
/// send what it answers. Stops at the first error, which is returned.
fn run(hs: &mut Handshake, peer: &[u8], piece: usize, room: usize) -> Option<TlsError> {
    let mut sent = Vec::new();
    drain(hs, room, &mut sent);
    let mut pending: Vec<u8> = Vec::new();
    let mut failed = None;
    for chunk in peer.chunks(piece) {
        pending.extend_from_slice(chunk);
        match hs.read(&pending) {
            Ok(used) => {
                assert!(used <= pending.len());
                // Whole records only, each of a size TLS allows.
                let (lens, _) = records(&pending[..used]);
                assert_eq!(lens.iter().sum::<usize>(), used, "a record taken in part");
                pending.drain(..used);
            }
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
        drain(hs, room, &mut sent);
        assert!(!hs.is_done(), "a handshake with a forged peer completed");
    }
    drain(hs, room, &mut sent);
    let (_, partial) = records(&sent);
    assert!(partial.is_empty(), "a record written in part");
    failed
}

/// `peer` as handshake messages, each in a record of its own: a type,
/// a two-byte length and that many bytes, each message.
fn framed(peer: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(peer.len() + peer.len() / 2);
    let mut rest = peer;
    while let [kind, hi, lo, more @ ..] = rest {
        let len = usize::from(u16::from_be_bytes([*hi, *lo])).min(more.len());
        let (body, tail) = more.split_at(len.min(BODY_MAX - 4));
        out.extend_from_slice(&[22, 3, 3]);
        out.extend_from_slice(&((body.len() + 4) as u16).to_be_bytes());
        out.push(*kind);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend_from_slice(body);
        rest = tail;
    }
    out
}

fuzz_target!(|data: &[u8]| {
    let [how, piece, room, peer @ ..] = data else {
        return;
    };
    let framed_peer;
    let peer = if how & 0x80 != 0 {
        framed_peer = framed(peer);
        &framed_peer[..]
    } else {
        peer
    };
    let s = setups();
    let at = usize::from(how >> 1) % PROVIDERS.len();
    let mut hs = if how & 1 == 0 {
        Handshake::server(&s.servers[at]).expect("a server handshake")
    } else {
        Handshake::client(&s.clients[at], NAME).expect("a client handshake")
    };
    let piece = usize::from(*piece).max(1) * 16;
    let room = usize::from(*room).max(1);
    if let Some(e) = run(&mut hs, peer, piece, room) {
        assert!(
            matches!(
                e,
                TlsError::Handshake | TlsError::BadRecord | TlsError::BadCertificate
            ),
            "{e:?}"
        );
    }
    assert!(!hs.is_done(), "a handshake with a forged peer completed");
    let (mut tx, mut rx) = (Direction::new(), Direction::new());
    assert_eq!(hs.finish(&mut tx, &mut rx), Err(TlsError::NotDone));
});
