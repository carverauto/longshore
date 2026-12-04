// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Mutual TLS and live TLS rotation through `Net`: replacing both sides or
//! one side at a time without disturbing connections already up.

use super::*;
use longshore_tcp::Tls;

fn mtls_pki(ca_name: &str) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    use rcgen::{
        BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer,
        KeyPair, KeyUsagePurpose,
    };
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, ca_name);
    ca_params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca_params, ca_key);
    let leaf_key = KeyPair::generate().unwrap();
    let mut leaf = CertificateParams::new(vec![NAME.to_string()]).unwrap();
    leaf.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ];
    let cert = leaf.signed_by(&leaf_key, &issuer).unwrap();
    (
        ca.der().to_vec(),
        cert.der().to_vec(),
        leaf_key.serialize_der(),
    )
}

fn stale_rejected_while_open_receives(
    w: &mut World<SimIo>,
    stale: Conn,
    open_s: Conn,
) -> (Why, Vec<Vec<u8>>) {
    let mut closed = None;
    let mut received = Vec::new();
    for _ in 0..400 {
        w.turn();
        while let Some(ev) = w.client().0.next_event() {
            match ev {
                Event::Up(conn) if conn == stale => {}
                Event::Closed { conn, why } if conn == stale => closed = Some(why),
                Event::Up(_)
                | Event::Accepted { .. }
                | Event::Refused { .. }
                | Event::Readable(_)
                | Event::Writable(_)
                | Event::Down { .. }
                | Event::Closed { .. }
                | Event::ListenFailed { .. }
                | Event::Finished(_)
                | Event::Drained => panic!("unexpected client event: {ev:?}"),
            }
        }
        while let Some(ev) = w.server().0.next_event() {
            match ev {
                Event::Readable(conn) if conn == open_s => {
                    for (frame, bytes) in w.pull_all(open_s) {
                        received.push(bytes);
                        w.server().0.release(frame);
                    }
                }
                Event::Up(_)
                | Event::Accepted { .. }
                | Event::Refused { .. }
                | Event::Readable(_)
                | Event::Writable(_)
                | Event::Down { .. }
                | Event::Closed { .. }
                | Event::ListenFailed { .. }
                | Event::Finished(_)
                | Event::Drained => panic!("unexpected server event: {ev:?}"),
            }
        }
        if let (Some(reason), false) = (closed, received.is_empty()) {
            return (reason, received);
        }
    }
    panic!("stale rejection or open receive did not complete");
}

/// Turn until the client closes `conn`; it must not come `Up` first.
fn client_rejected_before_up(w: &mut World<SimIo>, conn: Conn) -> Why {
    let mut ended = None;
    w.until(|_, server, e| {
        match e {
            Event::Closed { conn: c, why } if !server && c == conn => ended = Some(why),
            Event::Up(_)
            | Event::Accepted { .. }
            | Event::Refused { .. }
            | Event::Readable(_)
            | Event::Writable(_)
            | Event::Down { .. }
            | Event::Closed { .. }
            | Event::ListenFailed { .. }
            | Event::Finished(_)
            | Event::Drained => panic!("unexpected {e:?} (server: {server})"),
        }
        ended.is_some()
    });
    ended.unwrap()
}

#[test]
fn set_tls_rotates_mtls_without_disrupting_open_connections() {
    let (ca1, cert1, key1) = mtls_pki("ca-1");
    let (ca2, cert2, key2) = mtls_pki("ca-2");
    let c1 = ClientSetup::with_roots_and_identity(&[&ca1], &[&cert1], &key1).unwrap();
    let s1 = ServerSetup::with_client_roots(&[&cert1], &key1, &[&ca1]).unwrap();
    let mut w = World::new_tls(
        &mut |l| sim(l, 5, Faults::NONE),
        Limits::BASE,
        secure::sizes(4, 0, 0),
        secure::sizes(0, 4, 1),
        &Certs::new(c1, s1, NAME),
    );
    let (open_c, open_s) = w.pair(Addr::Ip(sim_addr()), prefix());

    // Rotate server to CA 2 and give the client trust in CA 2 while keeping its CA 1 identity.
    let s2 = ServerSetup::with_client_roots(&[&cert2], &key2, &[&ca2]).unwrap();
    let c_stale = ClientSetup::with_roots_and_identity(&[&ca2], &[&cert1], &key1).unwrap();
    let old_server = sealed(|| w.server().0.set_tls(Tls::new().with_server(s2)));
    let old_client = sealed(|| w.client().0.set_tls(Tls::new().with_client(c_stale)));
    drop((old_server, old_client));

    let keep = check::prefixed(64, 9);
    assert!(w.send(open_c, &keep));
    let stale = {
        let (client, io) = w.client();
        client.connect_tls(io, sim_addr(), NAME, prefix()).unwrap()
    };
    let (why, received) = stale_rejected_while_open_receives(&mut w, stale, open_s);
    assert!(matches!(why, Why::Reset | Why::Tls), "{why:?}");
    assert_eq!(received, [keep]);

    // Rotate client to CA 2 inside a sealed region; fresh pair must be admitted and pass frames.
    let c2 = ClientSetup::with_roots_and_identity(&[&ca2], &[&cert2], &key2).unwrap();
    let old_stale = sealed(|| w.client().0.set_tls(Tls::new().with_client(c2)));
    drop(old_stale);
    for _ in 0..8 {
        w.turn();
        assert_eq!(w.server().0.next_event(), None);
        assert_eq!(w.client().0.next_event(), None);
    }
    let (fresh_c, fresh_s) = w.connect(Addr::Ip(sim_addr()), prefix());
    let fresh_msg = check::prefixed(48, 7);
    assert_eq!(
        w.exchange(fresh_c, fresh_s, std::slice::from_ref(&fresh_msg)),
        [fresh_msg]
    );

    // Rotate the server back to CA 1's identity while still admitting CA 2 clients:
    // the rotated client must have stopped trusting CA 1 and refuse before coming Up.
    let s_old = ServerSetup::with_client_roots(&[&cert1], &key1, &[&ca2]).unwrap();
    let old_s2 = sealed(|| w.server().0.set_tls(Tls::new().with_server(s_old)));
    drop(old_s2);
    let retired = {
        let (client, io) = w.client();
        client.connect_tls(io, sim_addr(), NAME, prefix()).unwrap()
    };
    assert_eq!(client_rejected_before_up(&mut w, retired), Why::Tls);
}

/// Turn until `server` closes `conn`; it must not come `Up` first.
fn server_rejected_before_up(w: &mut World<SimIo>, conn: Conn) -> Why {
    let mut ended = None;
    w.until(|_, is_server, ev| {
        match ev {
            Event::Closed { conn: c, why } if is_server && c == conn => ended = Some(why),
            Event::Up(_)
            | Event::Accepted { .. }
            | Event::Refused { .. }
            | Event::Readable(_)
            | Event::Writable(_)
            | Event::Down { .. }
            | Event::Closed { .. }
            | Event::ListenFailed { .. }
            | Event::Finished(_)
            | Event::Drained => panic!("unexpected {ev:?} (server: {is_server})"),
        }
        ended.is_some()
    });
    ended.unwrap()
}

/// Turn until `server` brings its own outbound `conn` up and accepts it.
fn server_self_connect_up(w: &mut World<SimIo>, conn: Conn) -> Conn {
    let (mut up, mut accepted) = (false, None);
    w.until(|_, is_server, ev| {
        match ev {
            Event::Up(c) if is_server && c == conn => up = true,
            Event::Accepted { conn: c, .. } if is_server => accepted = Some(c),
            Event::Up(_)
            | Event::Accepted { .. }
            | Event::Refused { .. }
            | Event::Readable(_)
            | Event::Writable(_)
            | Event::Down { .. }
            | Event::Closed { .. }
            | Event::ListenFailed { .. }
            | Event::Finished(_)
            | Event::Drained => panic!("unexpected {ev:?} (server: {is_server})"),
        }
        up && accepted.is_some()
    });
    accepted.unwrap()
}

#[test]
fn set_client_and_set_server_rotate_one_side_without_dropping_the_other() {
    let (ca1, cert1, key1) = mtls_pki("side-ca-1");
    let (ca2, cert2, key2) = mtls_pki("side-ca-2");
    let c1 = ClientSetup::with_roots_and_identity(&[&ca1], &[&cert1], &key1).unwrap();
    let s1 = ServerSetup::with_client_roots(&[&cert1], &key1, &[&ca1]).unwrap();
    let c2 = ClientSetup::with_roots_and_identity(&[&ca2], &[&cert2], &key2).unwrap();
    let s2 = ServerSetup::with_client_roots(&[&cert2], &key2, &[&ca2]).unwrap();

    // `server` both dials and listens on the shared backend (`connects = 2`, `accepts = 4`).
    let mut w = World::new_tls(
        &mut |l| sim(l, 17, Faults::NONE),
        Limits::BASE,
        secure::sizes(2, 0, 0),
        secure::sizes(2, 4, 1),
        &Certs::new(c1.clone(), s1, NAME),
    );
    assert!(sealed(|| w.server().0.set_client(c1)).is_none());

    let server_addr = Addr::Ip(sim_addr());
    let _sl = w.listen(server_addr, ListenConfig::new(prefix()));

    // Rotate only the server side to CA 2: its client side (CA 1) stays installed
    // (`connect_tls` succeeds, not `NoTls`) and fails TLS verification against `s2`.
    let old_s1 = sealed(|| w.server().0.set_server(s2.clone()));
    assert!(old_s1.is_some());
    drop(old_s1);
    let mismatch = {
        let (server, io) = w.server();
        server.connect_tls(io, server_addr, NAME, prefix()).unwrap()
    };
    assert_eq!(server_rejected_before_up(&mut w, mismatch), Why::Tls);

    // Rotate only the client side to CA 2: its server side (CA 2) stays intact,
    // so `server` dials its own listener and completes an mTLS handshake.
    let old_c1 = sealed(|| w.server().0.set_client(c2.clone()));
    assert!(old_c1.is_some());
    drop(old_c1);
    let self_c = {
        let (server, io) = w.server();
        server.connect_tls(io, server_addr, NAME, prefix()).unwrap()
    };
    let _self_s = server_self_connect_up(&mut w, self_c);

    // `client` also rotates its client side via `set_client` and exchanges a frame with `server`.
    let old_peer_c1 = sealed(|| w.client().0.set_client(c2));
    assert!(old_peer_c1.is_some());
    drop(old_peer_c1);
    let (c_conn, s_conn) = w.connect(server_addr, prefix());
    let msg = check::prefixed(32, 4);
    assert_eq!(
        w.exchange(c_conn, s_conn, std::slice::from_ref(&msg)),
        [msg]
    );

    // Replacing both sides with only a server turns off the client side.
    let old_both = sealed(|| w.server().0.set_tls(Tls::new().with_server(s2)));
    drop(old_both);
    let (server, io) = w.server();
    assert_eq!(
        server.connect_tls(io, server_addr, NAME, prefix()),
        Err(NetError::NoTls)
    );
}
