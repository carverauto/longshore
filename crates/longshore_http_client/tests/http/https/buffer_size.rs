// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! HTTPS TLS staging buffers sized independently of `buffer_size`.

use super::*;

/// TLS staging buffers can live in a smaller pool class (`Limits::aligned_buffers`)
/// than the object body buffers (`Limits::buffers`) while transferring bodies
/// many times larger than `tls_buffer_size`, with zero allocations.
#[test]
fn smaller_tls_buffers_in_aligned_pool_transfer_larger_bodies() {
    const BODY_BUF: u32 = 256 * 1024;
    const TLS_BUF: u32 = 40 * 1024; // > TLS_BUFFER_MIN (33,324), multiple of 4096.
    const PAYLOAD: u32 = 200 * 1024; // 5× larger than each TLS staging buffer.
    let (tx, rx) = (BufId::new(8), BufId::new(9));
    let limits = Limits::BASE
        .with_sockets_max(1 + CONNS * 2)
        .with_buffers(10)
        .with_buffer_size(BODY_BUF)
        .with_small_buffers(CONNS)
        .with_small_buffer_size(HEAD_MAX)
        .with_aligned_buffers(2 * CONNS)
        .with_aligned_buffer_size(TLS_BUF)
        .with_ops_max(CONNS * 3 + CONNS + 1 + 1);
    let id = identity(NAME);
    let client_cfg =
        client::ClientConfig::builder(CONNS, 1, limits.small(0).get(), BODY_BUF, 1 << 40)
            .head_max(HEAD_MAX)
            .request_timeout_ns(5_000 * MS)
            .zero_copy_min(4096)
            .tls_buffer_size(TLS_BUF)
            .build()
            .unwrap();
    assert_eq!(
        (client_cfg.tls_buffer_size(), client_cfg.tls_batch()),
        (TLS_BUF, TLS_BUF)
    );
    let srv_cfg =
        server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, 0, BODY_BUF, 2 << 40)
            .head_max(HEAD_MAX)
            .objects_max(2)
            .build()
            .unwrap();
    let faults = Faults::NONE
        .with_short_send(200_000)
        .with_partial_recv(200_000);
    let mut io = SimIo::new(limits, 99, faults);
    let mut server = Server::with_tls(srv_cfg, ServerSetup::new(&[&id.cert], &id.key).unwrap(), 4);
    let _: SocketAddr = server.start(&mut io, ADDR).unwrap();
    let client = Client::with_tls(
        client_cfg,
        ClientSetup::with_roots(&[&id.cert]).unwrap(),
        limits.aligned(0).get(),
    );
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
        .unwrap();
    let mut w = World {
        io,
        client,
        server,
        out: Completions::new(16),
        done: Vec::with_capacity(8),
    };
    for (i, b) in w.io.buf(tx)[..PAYLOAD as usize].iter_mut().enumerate() {
        *b = (i as u32).wrapping_mul(2654435761).to_le_bytes()[2];
    }
    let sent = w.io.buf(tx)[..PAYLOAD as usize].to_vec();
    let put = Request::new("PUT", "/big", NAME, 0, ADDR)
        .with_body(Some((tx, PAYLOAD)))
        .with_response_buf(Some(rx));
    w.client.start(&mut w.io, 100, &put).unwrap();
    w.run_until_done(1);
    ok(200, 0)(w.done[0].result());
    assert_eq!(w.server.object("/big"), Some(&sent[..]));
    w.io.buf(rx).fill(0x5A);
    let get = Request::new("GET", "/big", NAME, 0, ADDR).with_response_buf(Some(rx));
    w.client.start(&mut w.io, 101, &get).unwrap();
    w.run_until_done(2);
    ok(200, PAYLOAD)(w.done[1].result());
    assert!(w.io.buf(rx)[..PAYLOAD as usize] == sent[..]);
    assert_eq!(w.client.connects(), 1);
}
