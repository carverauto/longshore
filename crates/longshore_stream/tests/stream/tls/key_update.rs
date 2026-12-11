// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Simulator tests for TLS 1.3 `KeyUpdate` across all compiled providers,
//! receive paths (`recv`, `on_ring_recv`, `check_idle`) and `alloc_guard`.
//! Malformed post-handshake records are in `key_update_framing`.

use super::{
    identity, round_trip, setup_streams, BUF, CLIENT, C_RECV, C_RX, C_SEND, NAME, SCRATCH, S_BUF,
    S_SEND,
};
use longshore_common::io::alloc_guard::sealed;
use longshore_common::io::{Completions, Io, Op, Token, EBUSY};
use longshore_common::sim::{Faults, SimIo};
use longshore_stream::{IdleCheck, RingBytes, RingDst, Step, Stream};
use longshore_tls::handshake::{ClientSetup, ServerSetup};
use longshore_tls::record::Provider;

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

#[test]
fn key_update_waits_for_the_send_in_flight() {
    let id = identity(NAME);
    let cs = ClientSetup::with_roots(&[&id.cert]).unwrap();
    let ss = ServerSetup::new(&[&id.cert], &id.key).unwrap();
    let (mut io, mut client, mut server, c_step, s_step) =
        setup_streams(93, Faults::default(), &cs, &ss, NAME);
    assert_eq!((c_step, s_step), (Step::Done(0), Step::Done(0)));

    let mut out = Completions::new(16);
    sealed(|| {
        io.buf(S_BUF)[..2000].fill(0x3c);
        server.send(&mut io, S_BUF, 0, 2000, 4096);
        // The body's ciphertext has not gone out: the send buffer is its own.
        assert_eq!(server.send_key_update(&mut io, false), Step::Done(-EBUSY));
        assert_eq!(server.tx_key_updates(), 0);
        assert_eq!(flush_send(&mut io, &mut out, &mut server, S_SEND), 2000);
        assert_eq!(server.send_key_update(&mut io, false), Step::Pending);
        assert_eq!(flush_send(&mut io, &mut out, &mut server, S_SEND), 0);
        assert_eq!(server.tx_key_updates(), 1);

        // The client gets the whole body, intact, then the update.
        let mut got = 0u32;
        let mut step = client.recv(&mut io, C_RX, 0, 2000);
        loop {
            match step {
                Step::Pending => {
                    io.tick(true, &mut out).unwrap();
                    let c = out.pop().unwrap();
                    assert_eq!(c.token(), C_RECV);
                    step = client.on_recv(&mut io, c.result());
                }
                Step::Done(n) => {
                    got += u32::try_from(n).unwrap();
                    if got == 2000 {
                        break;
                    }
                    step = client.recv(&mut io, C_RX, got, 2000 - got);
                }
                Step::Tls(e) => panic!("client recv failed: {e:?}"),
            }
        }
        assert!(io.buf(C_RX)[..2000].iter().all(|b| *b == 0x3c));
    });
    // The update arrives with the next read, and both sides stay in step.
    round_trip(&mut io, &mut client, &mut server, 4096, 4096, 6);
    assert_eq!(client.rx_key_updates(), 1);
}
