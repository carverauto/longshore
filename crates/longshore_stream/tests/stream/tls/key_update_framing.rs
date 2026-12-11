// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Post-handshake `CONTENT_HANDSHAKE` framing: a raw server `Direction`
//! crafts exact records, valid and malformed, for a client `Stream`.

use super::{
    identity, BUF, CLIENT, C_CONN, C_RECV, C_RX, C_SEND, C_TLS_RX, C_TLS_TX, LISTENER, NAME,
    SERVER, S_ACCEPT, S_BUF, S_RECV, S_SEND, S_TLS_RX, S_TLS_TX,
};
use longshore_common::io::{BufId, Completions, Io, Limits, Op};
use longshore_common::sim::{Faults, SimIo};
use longshore_stream::{Step, Stream, TlsError};
use longshore_tls::handshake::{ClientSetup, Handshake, ServerSetup};
use longshore_tls::record::{
    Direction, CONTENT_ALERT, CONTENT_APPLICATION_DATA, CONTENT_HANDSHAKE, HANDSHAKE_KEY_UPDATE,
    HANDSHAKE_NEW_SESSION_TICKET, KEY_UPDATE_NOT_REQUESTED,
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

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

    // Any other record in the middle of a fragmented NewSessionTicket ->
    // BadRecord (RFC 8446 §5.1), a close_notify alert included.
    let interleaved: [(u8, &[u8]); 2] = [
        (CONTENT_APPLICATION_DATA, b"interleaved"),
        (CONTENT_ALERT, &[1, 0]),
    ];
    for (idx, (ctype, plain)) in interleaved.into_iter().enumerate() {
        let (mut io, mut client, mut stx, _srx) = setup_raw_server_pair(300 + idx as u64);
        send_raw_record(
            &mut io,
            &mut stx,
            CONTENT_HANDSHAKE,
            &[HANDSHAKE_NEW_SESSION_TICKET, 0, 0, 10, 1, 2],
        );
        send_raw_record(&mut io, &mut stx, ctype, plain);
        assert_eq!(
            recv_client_step(&mut io, &mut client, C_RX, 16),
            Step::Tls(TlsError::BadRecord),
            "interleaved content type {ctype}"
        );
    }
}
