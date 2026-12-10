// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Simulator tests for TLS 1.3 `KeyUpdate` across all compiled providers,
//! receive paths (`recv`, `on_ring_recv`, `check_idle`), `alloc_guard`, and
//! malformed post-handshake records.

use super::{
    identity, round_trip, setup_streams, BUF, CLIENT, C_CONN, C_RECV, C_RX, C_SEND, C_TLS_RX,
    C_TLS_TX, LISTENER, NAME, SCRATCH, SERVER, S_ACCEPT, S_BUF, S_RECV, S_SEND, S_TLS_RX, S_TLS_TX,
};
use longshore_common::io::alloc_guard::sealed;
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_stream::{IdleCheck, RingBytes, RingDst, Step, Stream, TlsError};
use longshore_tls::handshake::{ClientSetup, Handshake, ServerSetup};
use longshore_tls::record::{
    Direction, Provider, CONTENT_APPLICATION_DATA, CONTENT_HANDSHAKE, HANDSHAKE_KEY_UPDATE,
    HANDSHAKE_NEW_SESSION_TICKET, KEY_UPDATE_NOT_REQUESTED,
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

fn flush_send(io: &mut SimIo, out: &mut Completions, stream: &mut Stream, token: Token) -> i32 {
    loop {
        io.tick(true, out).unwrap();
        while let Some(c) = out.pop() {
            assert_eq!(c.token(), token);
            match stream.on_send(io, c.result()) {
                Step::Pending => {}
                Step::Done(n) => return n,
                Step::Tls(e) => panic!("unexpected send tls error: {e:?}"),
            }
        }
    }
}

fn run_key_update_flow(provider: Provider, faults: Faults) {
    let id = identity(NAME);
    let cs = ClientSetup::with_roots_using(provider, &[&id.cert]).unwrap();
    let ss = ServerSetup::new_using(provider, &[&id.cert], &id.key).unwrap();
    let (mut io, mut client, mut server, c_step, s_step) =
        setup_streams(77, faults, &cs, &ss, NAME);
    assert_eq!((c_step, s_step), (Step::Done(0), Step::Done(0)));

    let mut out = Completions::new(16);

    // 1. Initial round trip before any KeyUpdate.
    round_trip(&mut io, &mut client, &mut server, 4096, 4096, 1);

    // 2. Server sends KeyUpdate(update_not_requested) mid-stream; client rotates rx
    //    transparently under alloc_guard and does not mark tx_key_update_pending.
    sealed(|| {
        let step = server.send_key_update(&mut io, false);
        assert_eq!(step, Step::Pending);
        assert_eq!(flush_send(&mut io, &mut out, &mut server, S_SEND), 0);
        assert_eq!(server.tx_key_updates(), 1);
    });
    // Small rx_chunk forces spill path as well as direct open.
    round_trip(&mut io, &mut client, &mut server, 20_000, 128, 2);
    assert_eq!(client.rx_key_updates(), 1);
    assert_eq!(client.tx_key_updates(), 0);
    assert!(!client.key_update_pending());

    // 3. Server sends KeyUpdate(update_requested); client rotates rx and sets
    //    key_update_pending, then automatically prepends KeyUpdate(0) + rotates tx
    //    on its very next send.
    sealed(|| {
        assert_eq!(server.send_key_update(&mut io, true), Step::Pending);
        assert_eq!(flush_send(&mut io, &mut out, &mut server, S_SEND), 0);
        assert_eq!(server.tx_key_updates(), 2);

        // Server also sends 16 bytes under its new key so client's recv processes the KeyUpdate.
        io.buf(S_BUF)[..16].copy_from_slice(b"after req update");
        server.send(&mut io, S_BUF, 0, 16, 4096);
        assert_eq!(flush_send(&mut io, &mut out, &mut server, S_SEND), 16);

        let mut got = 0u32;
        let mut step = client.recv(&mut io, C_RX, 0, 16);
        while got < 16 {
            match step {
                Step::Pending => {
                    io.tick(true, &mut out).unwrap();
                    let c = out.pop().unwrap();
                    assert_eq!(c.token(), C_RECV);
                    step = client.on_recv(&mut io, c.result());
                }
                Step::Done(n) => {
                    got += u32::try_from(n).unwrap();
                    if got < 16 {
                        step = client.recv(&mut io, C_RX, got, 16 - got);
                    }
                }
                Step::Tls(e) => panic!("client recv failed after KeyUpdate(1): {e:?}"),
            }
        }
        assert_eq!(&io.buf(C_RX)[..16], b"after req update");
        assert_eq!(client.rx_key_updates(), 2);
        assert!(client.key_update_pending());
    });

    // Next round-trip: client's send automatically answers with KeyUpdate(0) and rotates tx.
    round_trip(&mut io, &mut client, &mut server, 18_000, 4096, 3);
    assert!(!client.key_update_pending());
    assert_eq!(client.tx_key_updates(), 1);
    assert_eq!(server.rx_key_updates(), 1);

    // 4. Client initiates KeyUpdate(update_requested) and two back-to-back requests
    //    coalesce cleanly into one server reply.
    sealed(|| {
        assert_eq!(client.send_key_update(&mut io, true), Step::Pending);
        assert_eq!(flush_send(&mut io, &mut out, &mut client, C_SEND), 0);
        assert_eq!(client.send_key_update(&mut io, true), Step::Pending);
        assert_eq!(flush_send(&mut io, &mut out, &mut client, C_SEND), 0);
        assert_eq!(client.tx_key_updates(), 3);
    });
    round_trip(&mut io, &mut client, &mut server, 24_000, 1024, 4);
    assert_eq!(server.rx_key_updates(), 3);
    assert_eq!(server.tx_key_updates(), 3);
    assert_eq!(client.rx_key_updates(), 3);
    assert!(!server.key_update_pending());
}

#[test]
fn mid_transfer_key_update_works_on_every_provider_under_alloc_guard() {
    let faults = Faults::NONE
        .with_short_send(250_000)
        .with_partial_recv(250_000)
        .with_delay(150_000);
    for provider in Provider::ALL.into_iter().filter(|p| p.compiled()) {
        run_key_update_flow(provider, Faults::default());
        run_key_update_flow(provider, faults);
    }
}

#[test]
fn idle_check_applies_key_update_and_counts_session_tickets() {
    let id = identity(NAME);
    let cs = ClientSetup::with_roots(&[&id.cert]).unwrap();
    let ss = ServerSetup::new(&[&id.cert], &id.key).unwrap();
    let (mut io, mut client, mut server, c_step, s_step) =
        setup_streams(88, Faults::default(), &cs, &ss, NAME);
    assert_eq!((c_step, s_step), (Step::Done(0), Step::Done(0)));

    let mut out = Completions::new(16);
    sealed(|| {
        // Server sends KeyUpdate(update_requested) while client is idle.
        assert_eq!(server.send_key_update(&mut io, true), Step::Pending);
        assert_eq!(flush_send(&mut io, &mut out, &mut server, S_SEND), 0);

        let mut check = client.check_idle(&mut io, SCRATCH, 0);
        while check == IdleCheck::Pending {
            io.tick(true, &mut out).unwrap();
            let c = out.pop().unwrap();
            assert_eq!(c.token(), C_RECV);
            check = client.on_idle_check(&mut io, c.result());
        }
        assert_eq!(check, IdleCheck::Clean);
        assert!(client.new_session_tickets() > 0);
        assert_eq!(client.rx_key_updates(), 1);
        assert!(client.key_update_pending());
    });

    // Next request on the pooled connection replies with KeyUpdate(0) and succeeds.
    round_trip(&mut io, &mut client, &mut server, 4096, 4096, 5);
    assert!(!client.key_update_pending());
    assert_eq!(client.tx_key_updates(), 1);
    assert_eq!(server.rx_key_updates(), 1);
}

#[test]
fn ring_recv_follows_key_update_across_ring_buffers() {
    let id = identity(NAME);
    let cs = ClientSetup::with_roots(&[&id.cert]).unwrap();
    let ss = ServerSetup::new(&[&id.cert], &id.key).unwrap();
    let (mut io, mut client, mut server, c_step, s_step) =
        setup_streams(91, Faults::default(), &cs, &ss, NAME);
    assert_eq!((c_step, s_step), (Step::Done(0), Step::Done(0)));

    let mut out = Completions::new(16);
    sealed(|| {
        // Server sends KeyUpdate(1) then 1000 bytes of application data.
        assert_eq!(server.send_key_update(&mut io, true), Step::Pending);
        assert_eq!(flush_send(&mut io, &mut out, &mut server, S_SEND), 0);
        io.buf(S_BUF)[..1000].fill(0x5c);
        server.send(&mut io, S_BUF, 0, 1000, 4096);
        assert_eq!(flush_send(&mut io, &mut out, &mut server, S_SEND), 1000);

        // Read raw ciphertext from CLIENT socket into SCRATCH in small chunks and feed on_ring_recv.
        let mut produced = 0u32;
        while produced < 1000 {
            io.submit(
                C_RECV,
                Op::Recv {
                    sock: CLIENT,
                    buf: SCRATCH,
                    off: 0,
                    len: 64,
                },
            )
            .unwrap();
            io.tick(true, &mut out).unwrap();
            let c = out.pop().unwrap();
            let got = u32::try_from(c.result()).unwrap();
            let mut off = 0u32;
            while off < got {
                let step = client
                    .on_ring_recv(
                        &mut io,
                        RingBytes::new(SCRATCH, off, got - off),
                        RingDst::new(C_RX, produced, BUF - produced),
                    )
                    .unwrap();
                off += step.consumed();
                produced += step.produced();
                assert!(!step.no_room() && !step.closed());
            }
        }
        assert!(io.buf(C_RX)[..1000].iter().all(|b| *b == 0x5c));
        assert_eq!(client.rx_key_updates(), 1);
        assert!(client.key_update_pending());
    });
}

fn drive_raw_server_handshake(
    io: &mut SimIo,
    client: &mut Stream,
    mut c_step: Step,
    s_hs: &mut Handshake,
) {
    let mut out = Completions::new(16);
    let mut to_server = Vec::new();
    let mut from_server = vec![0u8; 65_536];
    let mut s_recv_armed = false;
    let mut s_send_busy = false;

    while matches!(c_step, Step::Pending) || !s_hs.is_done() || s_send_busy {
        if !s_recv_armed && !s_hs.is_done() {
            io.submit(
                S_RECV,
                Op::Recv {
                    sock: SERVER,
                    buf: S_TLS_RX,
                    off: 0,
                    len: BUF,
                },
            )
            .unwrap();
            s_recv_armed = true;
        }
        io.tick(true, &mut out).unwrap();
        while let Some(c) = out.pop() {
            match c.token() {
                C_SEND => c_step = client.on_handshake(io, true, c.result()),
                C_RECV => c_step = client.on_handshake(io, false, c.result()),
                S_RECV => {
                    s_recv_armed = false;
                    let n = usize::try_from(c.result()).unwrap();
                    to_server.extend_from_slice(&io.buf(S_TLS_RX)[..n]);
                    let used = s_hs.read(&to_server).unwrap();
                    let _: std::vec::Drain<'_, u8> = to_server.drain(..used);
                    let w = s_hs.write(&mut from_server);
                    if w > 0 {
                        io.buf(S_TLS_TX)[..w].copy_from_slice(&from_server[..w]);
                        io.submit(
                            S_SEND,
                            Op::Send {
                                sock: SERVER,
                                buf: S_TLS_TX,
                                off: 0,
                                len: w as u32,
                                zero_copy: false,
                            },
                        )
                        .unwrap();
                        s_send_busy = true;
                    }
                }
                S_SEND => s_send_busy = false,
                other => panic!("unexpected token {other:?}"),
            }
        }
    }
    assert_eq!(c_step, Step::Done(0));
}

/// Setup a client `Stream` paired with a raw server `Direction` so tests can
/// craft exact post-handshake `CONTENT_HANDSHAKE` records (valid and invalid).
fn setup_raw_server_pair(seed: u64) -> (SimIo, Stream, Direction, Direction) {
    let id = identity(NAME);
    let cs = ClientSetup::with_roots(&[&id.cert]).unwrap();
    let ss = ServerSetup::new(&[&id.cert], &id.key).unwrap();
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 77)), 443);
    let limits = Limits::BASE
        .with_sockets_max(3)
        .with_buffers(8)
        .with_buffer_size(BUF)
        .with_ops_max(8);
    let mut io = SimIo::new(limits, seed, Faults::default());
    let _: SocketAddr = io.listen(LISTENER, addr).unwrap();
    io.submit(
        S_ACCEPT,
        Op::Accept {
            listener: LISTENER,
            sock: SERVER,
        },
    )
    .unwrap();
    io.submit(C_CONN, Op::Connect { sock: CLIENT, addr })
        .unwrap();
    let mut out = Completions::new(16);
    let mut up = 0;
    while up < 2 {
        io.tick(true, &mut out).unwrap();
        while out.pop().is_some() {
            up += 1;
        }
    }

    let mut client =
        Stream::new(CLIENT, C_SEND, C_RECV).with_tls_buffers(C_TLS_TX, C_TLS_RX, BUF, BUF, 4096);
    let mut s_hs = Handshake::server(&ss).unwrap();
    let c_hs = Handshake::client(&cs, NAME).unwrap();
    let c_step = client.start_handshake(&mut io, c_hs);
    drive_raw_server_handshake(&mut io, &mut client, c_step, &mut s_hs);
    let (mut stx, mut srx) = (Direction::new(), Direction::new());
    s_hs.finish(&mut stx, &mut srx).unwrap();
    (io, client, stx, srx)
}

fn send_raw_record(io: &mut SimIo, stx: &mut Direction, ctype: u8, plain: &[u8]) {
    let mut rec = vec![0u8; plain.len() + 64];
    let n = stx.seal(ctype, plain, &mut rec).unwrap();
    io.buf(S_BUF)[..n].copy_from_slice(&rec[..n]);
    io.submit(
        S_SEND,
        Op::Send {
            sock: SERVER,
            buf: S_BUF,
            off: 0,
            len: n as u32,
            zero_copy: false,
        },
    )
    .unwrap();
    let mut out = Completions::new(8);
    io.tick(true, &mut out).unwrap();
    while let Some(c) = out.pop() {
        assert_eq!(c.token(), S_SEND);
        assert_eq!(c.result(), i32::try_from(n).unwrap());
    }
}

fn recv_client_step(io: &mut SimIo, client: &mut Stream, buf: BufId, len: u32) -> Step {
    let mut out = Completions::new(8);
    let mut step = client.recv(io, buf, 0, len);
    while matches!(step, Step::Pending) {
        io.tick(true, &mut out).unwrap();
        let c = out.pop().unwrap();
        assert_eq!(c.token(), C_RECV);
        step = client.on_recv(io, c.result());
    }
    step
}

#[test]
fn post_handshake_framing_accepts_coalesced_and_fragmented() {
    let (mut io, mut client, mut stx, _srx) = setup_raw_server_pair(101);
    let initial_tickets = client.new_session_tickets();
    // Fragmented NewSessionTicket (header + 2 bytes, then remaining 4 bytes).
    send_raw_record(
        &mut io,
        &mut stx,
        CONTENT_HANDSHAKE,
        &[HANDSHAKE_NEW_SESSION_TICKET, 0, 0, 6, 1, 2],
    );
    send_raw_record(&mut io, &mut stx, CONTENT_HANDSHAKE, &[3, 4, 5, 6]);
    // Coalesced NewSessionTicket (len 2) followed by KeyUpdate(0) ending on record boundary.
    send_raw_record(
        &mut io,
        &mut stx,
        CONTENT_HANDSHAKE,
        &[
            HANDSHAKE_NEW_SESSION_TICKET,
            0,
            0,
            2,
            0xaa,
            0xbb,
            HANDSHAKE_KEY_UPDATE,
            0,
            0,
            1,
            KEY_UPDATE_NOT_REQUESTED,
        ],
    );
    stx.update_keys().unwrap();
    send_raw_record(&mut io, &mut stx, CONTENT_APPLICATION_DATA, b"ok!");

    assert_eq!(
        recv_client_step(&mut io, &mut client, C_RX, 3),
        Step::Done(3)
    );
    assert_eq!(&io.buf(C_RX)[..3], b"ok!");
    assert_eq!(client.rx_key_updates(), 1);
    assert!(client.new_session_tickets() >= initial_tickets + 2);
}

#[test]
fn post_handshake_framing_rejects_malformed_and_interleaved() {
    // Malformed post-handshake handshake records must all fail with BadRecord.
    let bad_records: &[&[u8]] = &[
        // Empty CONTENT_HANDSHAKE fragment (RFC 8446 §5.1).
        &[],
        // KeyUpdate with length != 1.
        &[HANDSHAKE_KEY_UPDATE, 0, 0, 0],
        &[HANDSHAKE_KEY_UPDATE, 0, 0, 2, 0, 0],
        // KeyUpdate with invalid request_update value 2.
        &[HANDSHAKE_KEY_UPDATE, 0, 0, 1, 2],
        // Trailing bytes after KeyUpdate in same record (RFC 8446 §5.1 boundary rule).
        &[
            HANDSHAKE_KEY_UPDATE,
            0,
            0,
            1,
            KEY_UPDATE_NOT_REQUESTED,
            HANDSHAKE_NEW_SESSION_TICKET,
            0,
            0,
            0,
        ],
        // Unexpected post-handshake message type (CertificateRequest = 13).
        &[13, 0, 0, 0],
    ];
    for (idx, payload) in bad_records.iter().enumerate() {
        let (mut io, mut client, mut stx, _srx) = setup_raw_server_pair(200 + idx as u64);
        send_raw_record(&mut io, &mut stx, CONTENT_HANDSHAKE, payload);
        assert_eq!(
            recv_client_step(&mut io, &mut client, C_RX, 16),
            Step::Tls(TlsError::BadRecord),
            "bad record case {idx}"
        );
    }

    // Interleaving application data mid-fragmented NewSessionTicket -> BadRecord.
    let (mut io, mut client, mut stx, _srx) = setup_raw_server_pair(300);
    send_raw_record(
        &mut io,
        &mut stx,
        CONTENT_HANDSHAKE,
        &[HANDSHAKE_NEW_SESSION_TICKET, 0, 0, 10, 1, 2],
    );
    send_raw_record(&mut io, &mut stx, CONTENT_APPLICATION_DATA, b"interleaved");
    assert_eq!(
        recv_client_step(&mut io, &mut client, C_RX, 16),
        Step::Tls(TlsError::BadRecord)
    );
}
