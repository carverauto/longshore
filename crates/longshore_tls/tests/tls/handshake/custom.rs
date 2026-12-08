// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Mutual TLS and caller-supplied `rustls` configuration tests.

use super::*;
use longshore_tls::handshake::crypto_provider;
use longshore_tls::provider::Provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection};
use std::sync::Arc;

/// Build a test CA and one leaf certificate signed by it for `name`.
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

#[cfg_attr(
    not(feature = "aws-lc"),
    expect(
        deprecated,
        reason = "rustls deprecates its ring provider for lacking post-quantum key exchange; longshore keeps ring as a selectable provider"
    )
)]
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

fn default_ticketer() -> Arc<dyn rustls::server::ProducesTickets> {
    #[cfg(feature = "aws-lc")]
    {
        rustls::crypto::aws_lc_rs::Ticketer::new().unwrap()
    }
    #[cfg(not(feature = "aws-lc"))]
    {
        rustls::crypto::ring::Ticketer::new().unwrap()
    }
}

fn client_config_with(
    provider: Arc<rustls::crypto::CryptoProvider>,
    ca: Option<&[u8]>,
) -> ClientConfig {
    let mut roots = RootCertStore::empty();
    if let Some(ca) = ca {
        roots.add(CertificateDer::from(ca.to_vec())).unwrap();
    }
    ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth()
}

fn server_config_with(
    provider: Arc<rustls::crypto::CryptoProvider>,
    id: &Identity,
) -> ServerConfig {
    ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(id.cert.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(id.key.clone())),
        )
        .unwrap()
}

fn finish_pair(cs: &ClientSetup, ss: &ServerSetup) -> Vec<u8> {
    let (mut c, mut s) = (
        Handshake::client(cs, NAME).unwrap(),
        Handshake::server(ss).unwrap(),
    );
    let leftover = run(&mut c, &mut s, 512).unwrap();
    let (mut ctx, mut crx, mut stx, mut srx) = (
        Direction::new(),
        Direction::new(),
        Direction::new(),
        Direction::new(),
    );
    c.finish(&mut ctx, &mut crx).unwrap();
    s.finish(&mut stx, &mut srx).unwrap();
    leftover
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
    let _: Vec<u8> = finish_pair(&trusted, &server);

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

#[test]
fn from_config_accepts_tls13_aes_gcm_and_refuses_other_suites() {
    let (ca, id) = signed_pki("cfg-ca", NAME);
    let provider = crypto_provider(Provider::preferred()).unwrap();
    let cs = ClientSetup::from_config(client_config_with(provider.clone(), Some(&ca))).unwrap();
    let ss = ServerSetup::from_config(server_config_with(provider, &id)).unwrap();
    let leftover = finish_pair(&cs, &ss);
    assert!(leftover.is_empty());

    // A mixed provider offering both AES-GCM and ChaCha20-Poly1305 is refused on both sides.
    let mixed = Arc::new(default_rustls_provider());
    assert!(mixed
        .cipher_suites
        .iter()
        .any(|suite| suite.suite() == rustls::CipherSuite::TLS13_AES_128_GCM_SHA256));
    assert!(mixed
        .cipher_suites
        .iter()
        .any(|suite| suite.suite() == rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256));
    assert_eq!(
        ClientSetup::from_config(client_config_with(mixed.clone(), None)).err(),
        Some(TlsError::Setup)
    );
    assert_eq!(
        ServerSetup::from_config(server_config_with(mixed, &id)).err(),
        Some(TlsError::Setup)
    );
}

#[test]
fn from_config_allows_early_data_and_full_record_but_rejects_other_fragment_limits() {
    let (ca, id) = signed_pki("limits-ca", NAME);
    let provider = crypto_provider(Provider::preferred()).unwrap();

    // Early data and a full-record fragment size (16384 + 5) work because
    // resumption/early data are disabled and a full record matches `None`.
    let mut client_ok = client_config_with(provider.clone(), Some(&ca));
    client_ok.enable_early_data = true;
    client_ok.max_fragment_size = Some(16_384 + 5);
    let cs = ClientSetup::from_config(client_ok).unwrap();

    let mut server_ok = server_config_with(provider.clone(), &id);
    server_ok.max_early_data_size = 1024;
    server_ok.max_fragment_size = Some(16_384 + 5);
    let ss = ServerSetup::from_config(server_ok).unwrap();
    let _: Vec<u8> = finish_pair(&cs, &ss);

    // Smaller or out-of-range fragment limits are rejected on both sides.
    for bad in [1024usize, 16_384 + 4, 16_384 + 6] {
        let mut frag_client = client_config_with(provider.clone(), None);
        frag_client.max_fragment_size = Some(bad);
        assert_eq!(
            ClientSetup::from_config(frag_client).err(),
            Some(TlsError::Setup),
            "client max_fragment_size={bad}"
        );

        let mut frag_server = server_config_with(provider.clone(), &id);
        frag_server.max_fragment_size = Some(bad);
        assert_eq!(
            ServerSetup::from_config(frag_server).err(),
            Some(TlsError::Setup),
            "server max_fragment_size={bad}"
        );
    }
}

fn mtls_server_config(
    provider: Arc<rustls::crypto::CryptoProvider>,
    id: &Identity,
    client_ca: &[u8],
    storage: Arc<dyn rustls::server::StoresServerSessions>,
    ticketer: Option<Arc<dyn rustls::server::ProducesTickets>>,
) -> ServerConfig {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(client_ca.to_vec())).unwrap();
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        provider.clone(),
    )
    .build()
    .unwrap();
    let mut cfg = ServerConfig::builder_with_provider(provider)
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

fn pump_raw_pair(c: &mut ClientConnection, s: &mut ServerConnection) {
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

fn drive_raw_client_against_server(
    c: &mut ClientConnection,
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
