// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! HTTPS: the client and the in-tree server over TLS on one simulated `Io`.
//! rustls performs each handshake; every record after it is sealed and
//! opened by `longshore_tls`. Allocation is forbidden throughout, except inside
//! the handshake's own scoped exception.

#![cfg(feature = "tls-core")]

use longshore_common::io::alloc_guard::{sealed, Guard};
use longshore_common::io::{BufId, Completions, Io, Limits, Op, Sock, Token};
use longshore_common::sim::{Faults, SimIo};
use longshore_http_client::client::{self, Client, Done, Error, Handled, Request, Response};
use longshore_http_client::server::{self, Behavior, Server};
use longshore_stream::TlsError;
use longshore_tls::handshake::{ClientSetup, ServerSetup};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

#[global_allocator]
static ALLOC: Guard = Guard;

const CONNS: u32 = 2;
/// Pool buffers must hold two TLS records.
const BUF: u32 = 64 * 1024;
const HEAD_MAX: u32 = 2048;
const MS: u64 = 1_000_000;
const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 80)), 443);
const HEARTBEAT: u64 = 1 << 50;
const NAME: &str = "objects.test";

// Buffers: client heads 0..2, client TLS 2..6, server (head, body) 6..10,
// server TLS 10..14, user tx 14, rx 15.
const TX: BufId = BufId::new(14);
const RX: BufId = BufId::new(15);
const LIMITS: Limits = Limits::BASE
    .with_sockets_max(1 + CONNS * 2)
    .with_buffers(16)
    .with_buffer_size(BUF)
    .with_ops_max(CONNS * 3 + CONNS + 1 + 1);

struct Identity {
    cert: Vec<u8>,
    key: Vec<u8>,
}

#[cfg(test)]
fn identity(name: &str) -> Identity {
    let k = rcgen::generate_simple_self_signed(vec![name.to_string()]).unwrap();
    Identity {
        cert: k.cert.der().to_vec(),
        key: k.signing_key.serialize_der(),
    }
}

struct World {
    io: SimIo,
    client: Client,
    server: Server,
    out: Completions,
    done: Vec<Done>,
}

/// The test client's configuration, for a test to change before building it.
fn client_builder() -> client::ClientConfigBuilder {
    client::ClientConfig::builder(CONNS, 1, 0, BUF, 1 << 40)
        .head_max(HEAD_MAX)
        .max_age_ns(60_000 * MS)
        .max_requests(1000)
        .request_timeout_ns(2_000 * MS)
        .zero_copy_min(4096)
        .tls_batch(256 * 1024)
}

#[cfg(test)]
fn client_cfg() -> client::ClientConfig {
    client_builder().build().unwrap()
}

#[cfg(test)]
fn server_cfg() -> server::ServerConfig {
    server::ServerConfig::builder(Sock::new(0), CONNS, 1 + CONNS, 6, BUF, 2 << 40)
        .head_max(HEAD_MAX)
        .objects_max(2)
        .build()
        .unwrap()
}

/// `client_tls` and `server_tls` choose each side's protocol independently.
fn world_with(
    seed: u64,
    faults: Faults,
    client_tls: Option<ClientSetup>,
    server_tls: Option<ServerSetup>,
) -> World {
    world_cfg(seed, faults, client_cfg(), client_tls, server_tls)
}

#[cfg(test)]
fn world_cfg(
    seed: u64,
    faults: Faults,
    cfg: client::ClientConfig,
    client_tls: Option<ClientSetup>,
    server_tls: Option<ServerSetup>,
) -> World {
    let mut io = SimIo::new(LIMITS, seed, faults);
    let mut server = match server_tls {
        Some(s) => Server::with_tls(server_cfg(), s, 10),
        None => Server::new(server_cfg()),
    };
    let _: SocketAddr = server.start(&mut io, ADDR).unwrap();
    let client = match client_tls {
        Some(s) => Client::with_tls(cfg, s, 2),
        None => Client::new(cfg),
    };
    io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
        .unwrap();
    World {
        io,
        client,
        server,
        out: Completions::new(16),
        done: Vec::with_capacity(64),
    }
}

#[cfg(test)]
fn world(seed: u64, faults: Faults) -> World {
    let id = identity(NAME);
    world_with(
        seed,
        faults,
        Some(ClientSetup::with_roots(&[&id.cert]).unwrap()),
        Some(ServerSetup::new(&[&id.cert], &id.key).unwrap()),
    )
}

#[cfg(test)]
impl World {
    fn run_until_done(&mut self, n: usize) {
        let World {
            io,
            client,
            server,
            out,
            done,
        } = self;
        sealed(|| {
            while done.len() < n {
                io.tick(true, out).expect("simulation deadlock");
                while let Some(c) = out.pop() {
                    if c.token().get() == HEARTBEAT {
                        client.tick(io);
                        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                            .unwrap();
                        continue;
                    }
                    match client.on_completion(io, c) {
                        Handled::Done(d) => done.push(d),
                        Handled::Pending => {}
                        Handled::NotMine => {
                            assert!(server.on_completion(io, c), "unrouted completion {c:?}")
                        }
                    }
                }
            }
        })
    }

    /// Let both sides settle (closes, keep-alive bookkeeping) for `ms` of
    /// virtual time. No request may be in flight.
    fn settle(&mut self, ms: u64) {
        let until = self.io.now_ns() + ms * MS;
        let World {
            io,
            client,
            server,
            out,
            ..
        } = self;
        sealed(|| {
            while io.now_ns() < until {
                io.tick(true, out).expect("simulation deadlock");
                while let Some(c) = out.pop() {
                    if c.token().get() == HEARTBEAT {
                        client.tick(io);
                        io.submit(Token::new(HEARTBEAT), Op::Timeout { nanos: 10 * MS })
                            .unwrap();
                    } else if client.on_completion(io, c) == Handled::NotMine {
                        let _: bool = server.on_completion(io, c);
                    }
                }
            }
        })
    }

    fn request(
        &mut self,
        method: &str,
        target: &str,
        body: Option<u32>,
    ) -> Result<Response, Error> {
        let token = self.done.len() as u64 + 100;
        let req = Request::new(method, target, NAME, 0, ADDR)
            .with_headers(&[("x-test", b"1")])
            .with_body(body.map(|n| (TX, n)))
            .with_response_buf(Some(RX));
        self.client
            .start(&mut self.io, token, &req)
            .expect("a connection should be free");
        self.run_until_done(self.done.len() + 1);
        let d = *self.done.last().unwrap();
        assert_eq!(d.token(), token);
        d.result()
    }

    fn fill_tx(&mut self, len: u32, pattern: u8) {
        for (i, b) in self.io.buf(TX)[..len as usize].iter_mut().enumerate() {
            *b = (i as u32).wrapping_mul(2654435761).to_le_bytes()[1] ^ pattern;
        }
    }
}

#[cfg(test)]
fn ok(status: u16, body_len: u32) -> impl Fn(Result<Response, Error>) {
    move |r| match r {
        Ok(resp) => assert_eq!((resp.status(), resp.body_len()), (status, body_len)),
        Err(e) => panic!("expected {status}, got {e:?}"),
    }
}

/// The length of the `NoSuchKey` document the server answers a GET of the
/// missing `key` with, as S3 does: its key is named in it.
#[cfg(test)]
const fn no_such_key_len(key: &str) -> u32 {
    let around = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>NoSuchKey</Code>\
        <Message>The specified key does not exist.</Message><Key></Key></Error>";
    (around.len() + key.len()) as u32
}

#[test]
fn put_then_get_round_trips_over_tls_on_one_connection() {
    let mut w = world(1, Faults::default());
    // Sizes around record boundaries: empty, one byte, exactly one record,
    // one byte more, and several records.
    for (i, len) in [0u32, 1, 16_384, 16_385, 60_000].into_iter().enumerate() {
        w.fill_tx(len, i as u8);
        ok(200, 0)(w.request("PUT", "/k", Some(len)));
        assert_eq!(w.server.object_len("/k"), Some(len));
        let sent = w.io.buf(TX)[..len as usize].to_vec();
        assert_eq!(
            w.server.object("/k"),
            Some(&sent[..]),
            "{len} bytes: server stored something else"
        );
        w.io.buf(RX).fill(0xA5);
        ok(200, len)(w.request("GET", "/k", None));
        assert!(
            w.io.buf(RX)[..len as usize] == sent[..],
            "{len} bytes: fetched bytes differ"
        );
        assert!(
            w.io.buf(RX)[len as usize..].iter().all(|b| *b == 0xA5),
            "{len} bytes: the buffer was changed past the body"
        );
    }
    ok(200, 0)(w.request("HEAD", "/k", None));
    ok(404, no_such_key_len("missing"))(w.request("GET", "/missing", None));
    assert_eq!(
        (w.client.connects(), w.server.accepted()),
        (1, 1),
        "one handshake served every request"
    );
}

/// Records split across reads, sends accepted in pieces, completions
/// delayed: the plaintext is unchanged.
#[test]
fn tls_survives_short_writes_partial_reads_and_delays() {
    let faults = Faults::NONE
        .with_short_send(300_000)
        .with_partial_recv(300_000)
        .with_delay(200_000);
    for seed in 0..25 {
        let mut w = world(seed, faults);
        w.fill_tx(50_000, seed as u8);
        ok(200, 0)(w.request("PUT", "/k", Some(50_000)));
        ok(200, 50_000)(w.request("GET", "/k", None));
        let sent = w.io.buf(TX)[..50_000].to_vec();
        assert!(
            w.io.buf(RX)[..50_000] == sent[..],
            "seed {seed}: fetched bytes differ"
        );
        assert_eq!(
            w.server.object("/k"),
            Some(&sent[..]),
            "seed {seed}: stored bytes differ"
        );
    }
}

/// TLS authenticates every record, so a flipped bit can never reach the
/// application: a request either succeeds with exact bytes or fails.
#[test]
fn a_flipped_bit_fails_the_request_and_never_corrupts_data() {
    let faults = Faults::NONE
        .with_bit_flip(20_000)
        .with_short_send(100_000)
        .with_partial_recv(100_000);
    let (mut clean, mut failed) = (0, 0);
    for seed in 0..60 {
        let mut w = world(seed, faults);
        w.fill_tx(40_000, seed as u8);
        let sent = w.io.buf(TX)[..40_000].to_vec();
        match w.request("PUT", "/k", Some(40_000)) {
            Ok(r) => {
                assert_eq!(r.status(), 200, "seed {seed}");
                assert_eq!(
                    w.server.object("/k"),
                    Some(&sent[..]),
                    "seed {seed}: PUT succeeded with damaged bytes"
                );
            }
            Err(Error::Tls(_) | Error::Io(_) | Error::Closed { .. } | Error::Timeout) => {
                failed += 1;
                // Whatever the server holds, it is not a damaged version.
                assert!(
                    w.server.object("/k").is_none_or(|o| o == &sent[..]),
                    "seed {seed}: server stored damaged bytes"
                );
                continue;
            }
            Err(e) => panic!("seed {seed}: unexpected {e:?}"),
        }
        match w.request("GET", "/k", None) {
            Ok(r) => {
                assert_eq!((r.status(), r.body_len()), (200, 40_000), "seed {seed}");
                assert!(
                    w.io.buf(RX)[..40_000] == sent[..],
                    "seed {seed}: GET succeeded with damaged bytes"
                );
                clean += 1;
            }
            Err(Error::Tls(_) | Error::Io(_) | Error::Closed { .. } | Error::Timeout) => {
                failed += 1
            }
            Err(e) => panic!("seed {seed}: unexpected {e:?}"),
        }
    }
    assert!(
        clean >= 10 && failed >= 10,
        "expected both outcomes, got {clean} clean and {failed} failed"
    );
}

#[test]
fn an_untrusted_or_misnamed_certificate_fails_before_any_request_is_sent() {
    let (server_id, other) = (identity(NAME), identity(NAME));
    // The client trusts a different certificate.
    let mut untrusted = world_with(
        2,
        Faults::default(),
        Some(ClientSetup::with_roots(&[&other.cert]).unwrap()),
        Some(ServerSetup::new(&[&server_id.cert], &server_id.key).unwrap()),
    );
    assert_eq!(
        untrusted.request("GET", "/k", None),
        Err(Error::Tls(TlsError::BadCertificate))
    );
    assert_eq!(
        untrusted.server.requests(),
        0,
        "no request may reach a server the client does not trust"
    );
    // The certificate is trusted but is for another name.
    let wrong = identity("elsewhere.test");
    let mut misnamed = world_with(
        3,
        Faults::default(),
        Some(ClientSetup::with_roots(&[&wrong.cert]).unwrap()),
        Some(ServerSetup::new(&[&wrong.cert], &wrong.key).unwrap()),
    );
    assert_eq!(
        misnamed.request("GET", "/k", None),
        Err(Error::Tls(TlsError::BadCertificate))
    );
    assert_eq!(
        (misnamed.server.requests(), misnamed.client.in_flight()),
        (0, 0)
    );
}

#[test]
fn protocol_mismatches_fail_cleanly() {
    let id = identity(NAME);
    // TLS client, plain server. This server keeps waiting for a request head
    // that never comes, so the client's timeout ends it; a server that
    // answered in HTTP would be rejected as a bad record instead.
    let mut tls_to_plain = world_with(
        4,
        Faults::default(),
        Some(ClientSetup::with_roots(&[&id.cert]).unwrap()),
        None,
    );
    assert_eq!(
        tls_to_plain.request("GET", "/k", None),
        Err(Error::Timeout),
        "TLS to a plain port must fail, not hang"
    );
    assert_eq!(tls_to_plain.client.in_flight(), 0);
    // Plain client, TLS server: the server drops what is not a handshake.
    let mut plain_to_tls = world_with(
        5,
        Faults::default(),
        None,
        Some(ServerSetup::new(&[&id.cert], &id.key).unwrap()),
    );
    assert_eq!(
        plain_to_tls.request("GET", "/k", None),
        Err(Error::Closed { reused: false }),
        "plain request to a TLS port must fail, not hang"
    );
    assert_eq!(plain_to_tls.client.in_flight(), 0);
}

#[test]
fn timeouts_and_server_failures_work_the_same_over_tls() {
    let mut w = world(6, Faults::default());
    w.fill_tx(1000, 0);
    ok(200, 0)(w.request("PUT", "/k", Some(1000)));
    w.server.script(Behavior::Stall);
    assert_eq!(w.request("GET", "/k", None), Err(Error::Timeout));
    w.server.script(Behavior::TruncateBody);
    assert_eq!(
        w.request("GET", "/k", None),
        Err(Error::Closed { reused: false }),
        "the timeout cost the first connection, so this one is new"
    );
    w.server.script(Behavior::Status(503));
    ok(503, 0)(w.request("GET", "/k", None));
    ok(200, 1000)(w.request("GET", "/k", None));
    assert_eq!(w.client.in_flight(), 0);
    assert_eq!(
        w.client.connects(),
        3,
        "a new handshake after each of the two failures"
    );
}

#[test]
fn chunked_responses_work_over_tls() {
    let mut w = world(
        7,
        Faults::NONE
            .with_partial_recv(300_000)
            .with_short_send(300_000),
    );
    w.fill_tx(30_000, 4);
    ok(200, 0)(w.request("PUT", "/k", Some(30_000)));
    let sent = w.io.buf(TX)[..30_000].to_vec();
    for chunk in [500u32, 16_384, 30_000] {
        w.server.script(Behavior::ChunkedBody(chunk));
        ok(200, 30_000)(w.request("GET", "/k", None));
        assert!(w.io.buf(RX)[..30_000] == sent[..], "chunk size {chunk}");
    }
    assert_eq!(w.client.connects(), 1);
}

/// Traffic keys are never used past the configured number of records: a
/// connection that reaches it finishes its request, is closed, and the next
/// request handshakes again. No request fails and no byte changes.
#[test]
fn a_connection_is_replaced_before_its_keys_wear_out() {
    let id = identity(NAME);
    let cfg = client_builder().tls_records_max(12).build().unwrap();
    let mut w = world_cfg(
        21,
        Faults::default(),
        cfg,
        Some(ClientSetup::with_roots(&[&id.cert]).unwrap()),
        Some(ServerSetup::new(&[&id.cert], &id.key).unwrap()),
    );
    // 60 000 bytes is four records each way, so the limit is reached every
    // second or third request.
    for i in 0..12u8 {
        w.fill_tx(60_000, i);
        ok(200, 0)(w.request("PUT", "/k", Some(60_000)));
        ok(200, 60_000)(w.request("GET", "/k", None));
        let sent = w.io.buf(TX)[..60_000].to_vec();
        assert!(
            w.io.buf(RX)[..60_000] == sent[..],
            "round {i}: fetched bytes differ"
        );
    }
    assert!(
        (4..=24).contains(&w.client.connects()),
        "24 requests of about 5 records against a limit of 12 need several connections, not {}",
        w.client.connects()
    );
    assert_eq!(w.client.connects(), w.server.accepted());

    // With the default limit the same work stays on one connection.
    let mut default_limit = world(21, Faults::default());
    for i in 0..12u8 {
        default_limit.fill_tx(60_000, i);
        ok(200, 0)(default_limit.request("PUT", "/k", Some(60_000)));
        ok(200, 60_000)(default_limit.request("GET", "/k", None));
    }
    assert_eq!(default_limit.client.connects(), 1);
}

/// A server that sends bytes past the body it declared, inside the same
/// record: the extra plaintext must fail the request and must never be read
/// as the response to the next one.
#[test]
fn bytes_past_the_declared_body_are_rejected_over_tls() {
    // Larger than the head buffer, so the body's tail and the extra bytes
    // are still waiting, decrypted, after the head has been read.
    let body_len = HEAD_MAX as usize + 500;
    let mut reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {body_len}\r\n\r\n").into_bytes();
    reply.extend(std::iter::repeat_n(b'b', body_len));
    let honest: &'static [u8] = Box::leak(reply.clone().into_boxed_slice());
    reply.extend_from_slice(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
    let smuggling: &'static [u8] = Box::leak(reply.into_boxed_slice());

    // The same reply without the extra bytes is a good response. (A scripted
    // reply closes its connection, so each case gets its own world.)
    let mut w = world(31, Faults::default());
    w.server.script(Behavior::Raw(honest));
    ok(200, body_len as u32)(w.request("GET", "/k", None));

    w = world(31, Faults::default());
    w.server.script(Behavior::Raw(smuggling));
    assert_eq!(
        w.request("GET", "/k", None),
        Err(Error::Head(
            longshore_http_client::head::HttpError::BadFraming
        ))
    );
    // The next request gets its own answer on a new connection.
    ok(404, no_such_key_len("missing"))(w.request("GET", "/missing", None));
}

/// A Host value may carry a port; the name the certificate is checked
/// against may not. The handshake must use the host alone.
#[test]
fn the_server_name_is_the_host_without_its_port() {
    let mut w = world(41, Faults::default());
    let host = format!("{NAME}:8443");
    let req = Request::new("GET", "/missing", &host, 0, ADDR).with_response_buf(Some(RX));
    w.client
        .start(&mut w.io, 500, &req)
        .expect("a connection should be free");
    w.run_until_done(1);
    assert_eq!(
        w.done[0].result().map(|r| r.status()),
        Ok(404),
        "the handshake must succeed and the request be answered"
    );
}

/// A fatal alert from the server is a TLS failure with its description,
/// not an orderly close that looks like a stale connection.
#[test]
fn a_fatal_alert_is_reported_as_a_tls_error() {
    let mut w = world(42, Faults::default());
    ok(404, no_such_key_len("missing"))(w.request("GET", "/missing", None));
    // 116 is certificate_required, what a server demanding a client certificate sends.
    w.server.script(Behavior::TlsAlert(116));
    assert_eq!(
        w.request("GET", "/missing", None),
        Err(Error::Tls(TlsError::Alert(116)))
    );
    // The connection is gone; the next request handshakes again and works.
    ok(404, no_such_key_len("missing"))(w.request("GET", "/missing", None));
    assert_eq!(w.client.connects(), 2);
}

/// The same over TLS, with the extra bytes in a record of their own: the
/// response fills one record exactly and a second record follows it.
#[test]
fn a_record_after_a_complete_response_is_not_taken_for_the_next_response() {
    let head = |n: usize| format!("HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n");
    // Head and body together are one full record of 16384 bytes.
    let body_len = 16384 - head(16000).len();
    let mut reply = head(body_len).into_bytes();
    reply.extend(std::iter::repeat_n(b'b', body_len));
    assert_eq!(reply.len(), 16384);
    reply.extend_from_slice(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nwrong");
    let reply: &'static [u8] = Box::leak(reply.into_boxed_slice());

    let mut w = world(43, Faults::default());
    w.server.script(Behavior::Raw(reply));
    ok(200, body_len as u32)(w.request("GET", "/k", None));
    ok(404, no_such_key_len("missing"))(w.request("GET", "/missing", None));
    assert_eq!((w.client.idle_dirty(), w.client.connects()), (1, 2));
}

/// A TLS peer that closed while the connection sat idle is found by the
/// idle check, as on plain HTTP, and the request goes out on a new one.
#[test]
fn a_tls_connection_closed_while_idle_is_replaced_before_it_is_used() {
    const REPLY: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    let mut w = world(45, Faults::default());
    w.server.script(Behavior::Raw(REPLY));
    ok(200, 2)(w.request("GET", "/k", None));
    w.settle(20);
    ok(404, no_such_key_len("missing"))(w.request("GET", "/missing", None));
    assert_eq!(
        (
            w.client.idle_closed(),
            w.client.idle_dirty(),
            w.client.connects()
        ),
        (1, 0, 2)
    );
}

/// close_notify is an orderly close, not a failure of TLS: it is reported
/// like a peer closing a plain connection, so a retry layer treats it as a
/// stale connection.
#[test]
fn close_notify_in_place_of_a_response_is_a_close_not_a_tls_error() {
    let mut w = world(46, Faults::default());
    ok(404, no_such_key_len("missing"))(w.request("GET", "/missing", None));
    w.server.script(Behavior::TlsAlert(0));
    assert_eq!(
        w.request("GET", "/missing", None),
        Err(Error::Closed { reused: true })
    );
    ok(404, no_such_key_len("missing"))(w.request("GET", "/missing", None));
    assert_eq!((w.client.connects(), w.client.idle_closed()), (2, 0));
}

/// Session tickets arrive after the handshake as records that are not
/// application data. They must not make a healthy idle connection look used.
#[test]
fn an_idle_tls_connection_with_only_tickets_waiting_is_reused() {
    let mut w = world(44, Faults::default());
    for _ in 0..4 {
        ok(404, no_such_key_len("missing"))(w.request("GET", "/missing", None));
    }
    assert_eq!(
        (
            w.client.connects(),
            w.client.idle_dirty(),
            w.client.idle_closed()
        ),
        (1, 0, 0)
    );
}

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
