// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Handshake wrappers: client against server in memory, with the bytes
//! delivered in small pieces, then the record layer in both directions.

use longshore_common::io::alloc_guard::{sealed, Guard};
use longshore_tls::handshake::{ClientSetup, Handshake, ServerSetup, TlsError};
use longshore_tls::record::{Direction, CONTENT_APPLICATION_DATA, CONTENT_HANDSHAKE, OVERHEAD};

#[global_allocator]
static ALLOC: Guard = Guard;

const NAME: &str = "objects.test";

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

/// Run both sides to completion, moving at most `step` bytes per hop, and
/// return any bytes the peer sent after its handshake finished.
fn run(client: &mut Handshake, server: &mut Handshake, step: usize) -> Result<Vec<u8>, TlsError> {
    run_writing(client, server, step, 65536)
}

/// As [`run`], with `room` bytes offered to each `Handshake::write`.
#[cfg(test)]
fn run_writing(
    client: &mut Handshake,
    server: &mut Handshake,
    step: usize,
    room: usize,
) -> Result<Vec<u8>, TlsError> {
    let (mut to_server, mut to_client) = (Vec::new(), Vec::new());
    // How much of each queue has "arrived" so far: grows by `step` per turn,
    // so records straddle deliveries.
    let (mut at_server, mut at_client) = (0usize, 0usize);
    let mut buf = vec![0u8; room];
    for _ in 0..200_000 {
        let client_out = client.write(&mut buf);
        to_server.extend_from_slice(&buf[..client_out]);
        let server_out = server.write(&mut buf);
        to_client.extend_from_slice(&buf[..server_out]);
        at_server = (at_server + step).min(to_server.len());
        at_client = (at_client + step).min(to_client.len());
        let server_used = server.read(&to_server[..at_server])?;
        let _: std::vec::Drain<'_, u8> = to_server.drain(..server_used);
        at_server -= server_used;
        let client_used = client.read(&to_client[..at_client])?;
        let _: std::vec::Drain<'_, u8> = to_client.drain(..client_used);
        at_client -= client_used;
        if client.is_done() && server.is_done() && to_server.is_empty() {
            return Ok(to_client);
        }
    }
    panic!("handshake did not finish");
}

#[cfg(test)]
fn established(step: usize) -> (Direction, Direction, Direction, Direction, Vec<u8>) {
    let id = identity(NAME);
    let cs = ClientSetup::with_roots(&[&id.cert]).unwrap();
    let ss = ServerSetup::new(&[&id.cert], &id.key).unwrap();
    let (mut c, mut s) = (
        Handshake::client(&cs, NAME).unwrap(),
        Handshake::server(&ss).unwrap(),
    );
    let leftover = run(&mut c, &mut s, step).unwrap();
    let (mut ctx, mut crx, mut stx, mut srx) = (
        Direction::new(),
        Direction::new(),
        Direction::new(),
        Direction::new(),
    );
    c.finish(&mut ctx, &mut crx).unwrap();
    s.finish(&mut stx, &mut srx).unwrap();
    (ctx, crx, stx, srx, leftover)
}

#[test]
fn handshake_completes_and_the_record_layer_takes_over_in_both_directions() {
    for step in [1usize, 7, 100, 8192] {
        let (mut ctx, mut crx, mut stx, mut srx, leftover) = established(step);
        // Anything the server sent after its handshake (session tickets) must
        // open with the client's receive keys, as handshake-type records.
        // Without them nothing here would tell the two directions apart.
        assert!(!leftover.is_empty(), "step {step}: no session tickets");
        assert!(stx.sequence() > 0, "the tickets were sent under these keys");
        assert_eq!((ctx.sequence(), crx.sequence(), srx.sequence()), (0, 0, 0));
        let mut rest = &leftover[..];
        let mut out = vec![0u8; 20_000];
        while !rest.is_empty() {
            let len = longshore_tls::record::record_len(rest)
                .unwrap()
                .expect("whole record");
            let (ctype, _) = crx
                .open(&rest[..len], &mut out)
                .unwrap_or_else(|e| panic!("step {step}: leftover record: {e:?}"));
            assert_eq!(ctype, CONTENT_HANDSHAKE, "post-handshake message");
            rest = &rest[len..];
        }
        let mut rec = vec![0u8; 1000 + OVERHEAD];
        for (round, msg) in [&b"PUT /k HTTP/1.1\r\n\r\n"[..], &[0x5a; 1000]]
            .into_iter()
            .enumerate()
        {
            let c_len = ctx.seal(CONTENT_APPLICATION_DATA, msg, &mut rec).unwrap();
            assert_eq!(
                srx.open(&rec[..c_len], &mut out),
                Ok((CONTENT_APPLICATION_DATA, msg.len())),
                "step {step} round {round} client to server"
            );
            assert_eq!(&out[..msg.len()], msg);
            let s_len = stx.seal(CONTENT_APPLICATION_DATA, msg, &mut rec).unwrap();
            assert_eq!(
                crx.open(&rec[..s_len], &mut out),
                Ok((CONTENT_APPLICATION_DATA, msg.len())),
                "step {step} round {round} server to client"
            );
        }
    }
}

#[test]
fn an_untrusted_certificate_is_refused() {
    let id = identity(NAME);
    let other = identity(NAME);
    let ss = ServerSetup::new(&[&id.cert], &id.key).unwrap();
    // The client trusts a different certificate with the same name.
    let cs = ClientSetup::with_roots(&[&other.cert]).unwrap();
    let (mut c, mut s) = (
        Handshake::client(&cs, NAME).unwrap(),
        Handshake::server(&ss).unwrap(),
    );
    assert_eq!(run(&mut c, &mut s, 4096), Err(TlsError::BadCertificate));
    // And the public root set does not include a self-signed test certificate.
    let public_cs = ClientSetup::with_public_roots();
    (c, s) = (
        Handshake::client(&public_cs, NAME).unwrap(),
        Handshake::server(&ss).unwrap(),
    );
    assert_eq!(run(&mut c, &mut s, 4096), Err(TlsError::BadCertificate));
}

#[test]
fn a_certificate_for_another_name_is_refused() {
    let id = identity("other.test");
    let cs = ClientSetup::with_roots(&[&id.cert]).unwrap();
    let ss = ServerSetup::new(&[&id.cert], &id.key).unwrap();
    let (mut c, mut s) = (
        Handshake::client(&cs, NAME).unwrap(),
        Handshake::server(&ss).unwrap(),
    );
    assert_eq!(run(&mut c, &mut s, 4096), Err(TlsError::BadCertificate));
}

#[test]
fn finish_before_completion_and_garbage_input_are_errors() {
    let id = identity(NAME);
    let cs = ClientSetup::with_roots(&[&id.cert]).unwrap();
    let unfinished = Handshake::client(&cs, NAME).unwrap();
    assert_eq!(
        unfinished.finish(&mut Direction::new(), &mut Direction::new()),
        Err(TlsError::NotDone)
    );
    let mut c = Handshake::client(&cs, NAME).unwrap();
    assert_eq!(
        c.read(b"HTTP/1.1 400 Bad Request\r\n\r\n"),
        Err(TlsError::BadRecord),
        "a plain-HTTP answer on a TLS port"
    );
    assert_eq!(
        Handshake::client(&cs, "not a hostname").err(),
        Some(TlsError::Setup)
    );
}

/// `write` fills what it is given and keeps the rest for the next call, so a
/// flight larger than the send buffer goes out over several calls.
#[test]
fn flights_larger_than_the_write_buffer_go_out_in_pieces() {
    let id = identity(NAME);
    let cs = ClientSetup::with_roots(&[&id.cert]).unwrap();
    let ss = ServerSetup::new(&[&id.cert], &id.key).unwrap();
    for room in [1usize, 16, 333] {
        let (mut c, mut s) = (
            Handshake::client(&cs, NAME).unwrap(),
            Handshake::server(&ss).unwrap(),
        );
        // Nothing is written into no room, and nothing is lost by asking.
        assert_eq!(c.write(&mut []), 0);
        let _: Vec<u8> = run_writing(&mut c, &mut s, 4096, room)
            .unwrap_or_else(|e| panic!("room {room}: {e:?}"));
        let (mut ctx, mut srx) = (Direction::new(), Direction::new());
        c.finish(&mut ctx, &mut Direction::new()).unwrap();
        s.finish(&mut Direction::new(), &mut srx).unwrap();
        let (mut rec, mut out) = (vec![0u8; 100], vec![0u8; 100]);
        let n = ctx
            .seal(CONTENT_APPLICATION_DATA, b"after small writes", &mut rec)
            .unwrap();
        assert_eq!(
            srx.open(&rec[..n], &mut out),
            Ok((CONTENT_APPLICATION_DATA, 18)),
            "room {room}"
        );
        assert_eq!(&out[..18], b"after small writes");
    }
}

/// The allocation exception covers the handshake and nothing after it.
#[test]
fn the_handshake_runs_inside_a_sealed_region_and_records_stay_allocation_free() {
    let id = identity(NAME);
    let cs = ClientSetup::with_roots(&[&id.cert]).unwrap();
    let ss = ServerSetup::new(&[&id.cert], &id.key).unwrap();
    let (mut ctx, mut crx, mut stx, mut srx) = (
        Direction::new(),
        Direction::new(),
        Direction::new(),
        Direction::new(),
    );
    let (mut a, mut b) = (vec![0u8; 16_384], vec![0u8; 16_384]);
    let mut out = vec![0u8; 4096];
    let ok = sealed(|| {
        let (mut c, mut s) = (
            Handshake::client(&cs, NAME).unwrap(),
            Handshake::server(&ss).unwrap(),
        );
        // Fixed buffers only: this loop itself must not allocate.
        let (mut an, mut bn) = (0usize, 0usize);
        for _ in 0..1000 {
            an += c.write(&mut a[an..]);
            bn += s.write(&mut b[bn..]);
            let s_used = s.read(&a[..an]).unwrap();
            a.copy_within(s_used..an, 0);
            an -= s_used;
            let c_used = c.read(&b[..bn]).unwrap();
            b.copy_within(c_used..bn, 0);
            bn -= c_used;
            if c.is_done() && s.is_done() && an == 0 {
                break;
            }
        }
        c.finish(&mut ctx, &mut crx).unwrap();
        s.finish(&mut stx, &mut srx).unwrap();
        let n = ctx
            .seal(
                CONTENT_APPLICATION_DATA,
                b"sealed and still working",
                &mut a,
            )
            .unwrap();
        srx.open(&a[..n], &mut out) == Ok((CONTENT_APPLICATION_DATA, 24))
    });
    assert!(ok);
}

/// A certificate large enough that its handshake record exceeds what rustls
/// reads in one call. Real certificate chains are this big; the first
/// version of the wrapper lost the tail of such a record and hung.
#[test]
fn a_handshake_record_larger_than_one_read_is_fed_completely() {
    let names: Vec<String> = std::iter::once(NAME.to_string())
        .chain((0..400).map(|i| format!("alternative-name-number-{i}.objects.test")))
        .collect();
    let k = rcgen::generate_simple_self_signed(names).unwrap();
    let (cert, key) = (k.cert.der().to_vec(), k.signing_key.serialize_der());
    assert!(
        cert.len() > 8192,
        "certificate is only {} bytes",
        cert.len()
    );
    let cs = ClientSetup::with_roots(&[&cert]).unwrap();
    let ss = ServerSetup::new(&[&cert], &key).unwrap();
    for step in [1usize, 1000, 4096, 4097, 100_000] {
        let (mut c, mut s) = (
            Handshake::client(&cs, NAME).unwrap(),
            Handshake::server(&ss).unwrap(),
        );
        let _: Vec<u8> = run(&mut c, &mut s, step).unwrap_or_else(|e| panic!("step {step}: {e:?}"));
        let (mut ctx, mut crx, mut stx, mut srx) = (
            Direction::new(),
            Direction::new(),
            Direction::new(),
            Direction::new(),
        );
        c.finish(&mut ctx, &mut crx).unwrap();
        s.finish(&mut stx, &mut srx).unwrap();
        let (mut rec, mut out) = (vec![0u8; 100], vec![0u8; 100]);
        let n = ctx
            .seal(CONTENT_APPLICATION_DATA, b"after a large flight", &mut rec)
            .unwrap();
        assert_eq!(
            srx.open(&rec[..n], &mut out),
            Ok((CONTENT_APPLICATION_DATA, 20)),
            "step {step}"
        );
    }
}

/// Build a test CA and one leaf certificate signed by it for `name`.
#[cfg(test)]
fn signed_pki(ca_name: &str, name: &str) -> (Vec<u8>, Identity) {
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
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca_params, ca_key);
    let leaf_key = KeyPair::generate().unwrap();
    let mut leaf = CertificateParams::new(vec![name.to_string()]).unwrap();
    leaf.extended_key_usages = vec![
        ExtendedKeyUsagePurpose::ServerAuth,
        ExtendedKeyUsagePurpose::ClientAuth,
    ];
    let leaf_cert = leaf.signed_by(&leaf_key, &issuer).unwrap();
    (
        ca_cert.der().to_vec(),
        Identity {
            cert: leaf_cert.der().to_vec(),
            key: leaf_key.serialize_der(),
        },
    )
}

#[test]
fn mutual_tls_accepts_trusted_client_and_refuses_untrusted_or_missing() {
    let (ca, server_id) = signed_pki("ca-a", NAME);
    let (_other_ca, untrusted_client) = signed_pki("ca-b", "client.other");
    let server =
        ServerSetup::with_client_roots(&[&server_id.cert], &server_id.key, &[&ca]).unwrap();

    // Valid client cert signed by the trusted CA succeeds.
    let trusted =
        ClientSetup::with_roots_and_identity(&[&ca], &[&server_id.cert], &server_id.key).unwrap();
    let (mut ok_c, mut ok_s) = (
        Handshake::client(&trusted, NAME).unwrap(),
        Handshake::server(&server).unwrap(),
    );
    let _: Vec<u8> = run(&mut ok_c, &mut ok_s, 256).unwrap();
    let (mut ctx, mut crx, mut stx, mut srx) = (
        Direction::new(),
        Direction::new(),
        Direction::new(),
        Direction::new(),
    );
    ok_c.finish(&mut ctx, &mut crx).unwrap();
    ok_s.finish(&mut stx, &mut srx).unwrap();

    // Client without a certificate fails.
    let anon = ClientSetup::with_roots(&[&ca]).unwrap();
    let (mut anon_c, mut anon_s) = (
        Handshake::client(&anon, NAME).unwrap(),
        Handshake::server(&server).unwrap(),
    );
    assert_eq!(
        run(&mut anon_c, &mut anon_s, 256),
        Err(TlsError::BadCertificate)
    );

    // Client signed by another CA fails.
    let wrong = ClientSetup::with_roots_and_identity(
        &[&ca],
        &[&untrusted_client.cert],
        &untrusted_client.key,
    )
    .unwrap();
    let (mut bad_c, mut bad_s) = (
        Handshake::client(&wrong, NAME).unwrap(),
        Handshake::server(&server).unwrap(),
    );
    assert_eq!(
        run(&mut bad_c, &mut bad_s, 256),
        Err(TlsError::BadCertificate)
    );
}

#[cfg(test)]
fn default_rustls_provider() -> rustls::crypto::CryptoProvider {
    #[cfg(feature = "aws-lc")]
    {
        rustls::crypto::aws_lc_rs::default_provider()
    }
    #[cfg(not(feature = "aws-lc"))]
    {
        rustls::crypto::ring::default_provider()
    }
}

#[cfg(test)]
fn default_ticketer() -> std::sync::Arc<dyn rustls::server::ProducesTickets> {
    #[cfg(feature = "aws-lc")]
    {
        rustls::crypto::aws_lc_rs::Ticketer::new().unwrap()
    }
    #[cfg(not(feature = "aws-lc"))]
    {
        rustls::crypto::ring::Ticketer::new().unwrap()
    }
}

#[cfg(test)]
fn server_config_with(
    provider: std::sync::Arc<rustls::crypto::CryptoProvider>,
    id: &Identity,
) -> rustls::ServerConfig {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(id.cert.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(id.key.clone())),
        )
        .unwrap()
}

#[test]
fn from_config_accepts_tls13_aes_gcm_and_refuses_other_suites() {
    use longshore_tls::handshake::crypto_provider;
    use longshore_tls::provider::Provider;
    use rustls::pki_types::CertificateDer;
    use rustls::{ClientConfig, RootCertStore};

    let (ca, id) = signed_pki("cfg-ca", NAME);
    let provider = crypto_provider(Provider::preferred()).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(ca)).unwrap();
    let client_cfg = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let cs = ClientSetup::from_config(client_cfg).unwrap();
    let ss = ServerSetup::from_config(server_config_with(provider, &id)).unwrap();
    let (mut c, mut s) = (
        Handshake::client(&cs, NAME).unwrap(),
        Handshake::server(&ss).unwrap(),
    );
    let leftover = run(&mut c, &mut s, 512).unwrap();
    assert!(leftover.is_empty());
    let (mut ctx, mut crx, mut stx, mut srx) = (
        Direction::new(),
        Direction::new(),
        Direction::new(),
        Direction::new(),
    );
    c.finish(&mut ctx, &mut crx).unwrap();
    s.finish(&mut stx, &mut srx).unwrap();

    // A mixed provider offering both AES-GCM and ChaCha20-Poly1305 is refused on both sides.
    let mixed = std::sync::Arc::new(default_rustls_provider());
    assert!(mixed
        .cipher_suites
        .iter()
        .any(|suite| suite.suite() == rustls::CipherSuite::TLS13_AES_128_GCM_SHA256));
    assert!(mixed
        .cipher_suites
        .iter()
        .any(|suite| suite.suite() == rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256));
    let mixed_client = ClientConfig::builder_with_provider(mixed.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(RootCertStore::empty())
        .with_no_client_auth();
    assert_eq!(
        ClientSetup::from_config(mixed_client).err(),
        Some(TlsError::Setup)
    );
    assert_eq!(
        ServerSetup::from_config(server_config_with(mixed, &id)).err(),
        Some(TlsError::Setup)
    );
}

#[test]
fn from_config_rejects_early_data_and_fragment_limits() {
    use longshore_tls::handshake::crypto_provider;
    use longshore_tls::provider::Provider;
    use rustls::{ClientConfig, RootCertStore};

    let (_ca, id) = signed_pki("limits-ca", NAME);
    let provider = crypto_provider(Provider::preferred()).unwrap();

    let mut early_client = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(RootCertStore::empty())
        .with_no_client_auth();
    early_client.enable_early_data = true;
    assert_eq!(
        ClientSetup::from_config(early_client).err(),
        Some(TlsError::Setup)
    );

    let mut frag_client = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(RootCertStore::empty())
        .with_no_client_auth();
    frag_client.max_fragment_size = Some(1024);
    assert_eq!(
        ClientSetup::from_config(frag_client).err(),
        Some(TlsError::Setup)
    );

    let mut early_server = server_config_with(provider.clone(), &id);
    early_server.max_early_data_size = 1024;
    assert_eq!(
        ServerSetup::from_config(early_server).err(),
        Some(TlsError::Setup)
    );

    let mut frag_server = server_config_with(provider, &id);
    frag_server.max_fragment_size = Some(1024);
    assert_eq!(
        ServerSetup::from_config(frag_server).err(),
        Some(TlsError::Setup)
    );
}

#[cfg(test)]
fn mtls_server_config(
    provider: std::sync::Arc<rustls::crypto::CryptoProvider>,
    id: &Identity,
    client_ca: &[u8],
    storage: std::sync::Arc<dyn rustls::server::StoresServerSessions>,
    ticketer: Option<std::sync::Arc<dyn rustls::server::ProducesTickets>>,
) -> rustls::ServerConfig {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(client_ca.to_vec())).unwrap();
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        std::sync::Arc::new(roots),
        provider.clone(),
    )
    .build()
    .unwrap();
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![CertificateDer::from(id.cert.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(id.key.clone())),
        )
        .unwrap();
    cfg.session_storage = storage;
    if let Some(t) = ticketer {
        cfg.ticketer = t;
    }
    cfg.send_tls13_tickets = 2;
    cfg
}

#[cfg(test)]
fn pump_raw_pair(c: &mut rustls::ClientConnection, s: &mut rustls::ServerConnection) {
    let mut buf = Vec::new();
    for _ in 0..100 {
        buf.clear();
        while c.wants_write() {
            let _: usize = c.write_tls(&mut buf).unwrap();
        }
        if !buf.is_empty() {
            let mut slice = buf.as_slice();
            while !slice.is_empty() {
                let _: usize = s.read_tls(&mut slice).unwrap();
                let _: rustls::IoState = s.process_new_packets().unwrap();
            }
        }
        buf.clear();
        while s.wants_write() {
            let _: usize = s.write_tls(&mut buf).unwrap();
        }
        if !buf.is_empty() {
            let mut slice = buf.as_slice();
            while !slice.is_empty() {
                let _: usize = c.read_tls(&mut slice).unwrap();
                let _: rustls::IoState = c.process_new_packets().unwrap();
            }
        }
        if !c.is_handshaking() && !s.is_handshaking() && !c.wants_write() && !s.wants_write() {
            return;
        }
    }
    panic!("raw handshake did not finish");
}

#[cfg(test)]
fn drive_raw_client_against_server(
    c: &mut rustls::ClientConnection,
    hs: &mut Handshake,
) -> Result<(), TlsError> {
    let (mut to_server, mut to_client) = (Vec::new(), vec![0u8; 65536]);
    for _ in 0..100 {
        while c.wants_write() {
            let _: usize = c.write_tls(&mut to_server).unwrap();
        }
        let used = hs.read(&to_server)?;
        let _: std::vec::Drain<'_, u8> = to_server.drain(..used);
        let n = hs.write(&mut to_client);
        let mut slice = &to_client[..n];
        while !slice.is_empty() {
            let _: usize = c.read_tls(&mut slice).unwrap();
            let _: rustls::IoState = c.process_new_packets().unwrap();
        }
        if !c.is_handshaking() && hs.is_done() && to_server.is_empty() {
            return Ok(());
        }
    }
    panic!("handshake did not finish");
}

#[test]
fn from_config_disables_server_resumption_across_rotation() {
    use longshore_tls::handshake::crypto_provider;
    use longshore_tls::provider::Provider;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
    use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConnection};
    use std::sync::Arc;

    let (ca1, id1) = signed_pki("res-ca-1", NAME);
    let (ca2, id2) = signed_pki("res-ca-2", NAME);
    let provider = crypto_provider(Provider::preferred()).unwrap();

    for use_ticketer in [false, true] {
        let storage = rustls::server::ServerSessionMemoryCache::new(32);
        let ticketer = use_ticketer.then(default_ticketer);
        let mut client_roots = RootCertStore::empty();
        client_roots.add(CertificateDer::from(ca1.clone())).unwrap();
        client_roots.add(CertificateDer::from(ca2.clone())).unwrap();
        let client_cfg = Arc::new(
            ClientConfig::builder_with_provider(provider.clone())
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_root_certificates(client_roots)
                .with_client_auth_cert(
                    vec![CertificateDer::from(id1.cert.clone())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(id1.key.clone())),
                )
                .unwrap(),
        );

        let s1_raw = Arc::new(mtls_server_config(
            provider.clone(),
            &id1,
            &ca1,
            storage.clone(),
            ticketer.clone(),
        ));
        let name = ServerName::try_from(NAME).unwrap();
        let mut raw_c = ClientConnection::new(client_cfg.clone(), name.clone()).unwrap();
        let mut raw_s = ServerConnection::new(s1_raw).unwrap();
        pump_raw_pair(&mut raw_c, &mut raw_s);

        let s2_cfg = mtls_server_config(provider.clone(), &id2, &ca2, storage, ticketer);
        let s2 = ServerSetup::from_config(s2_cfg).unwrap();
        let mut resuming_c = ClientConnection::new(client_cfg, name).unwrap();
        let mut hs = Handshake::server(&s2).unwrap();
        assert_eq!(
            drive_raw_client_against_server(&mut resuming_c, &mut hs),
            Err(TlsError::BadCertificate),
            "use_ticketer={use_ticketer}"
        );
    }
}
