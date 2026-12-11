// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Mutual TLS and caller-supplied `rustls` configuration constructors.

use super::{crypto, is_supported_suite, parse_chain_and_key, ClientSetup, ServerSetup, TlsError};
use crate::provider::Provider;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::CertificateDer;
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::sync::Arc;

/// rustls's largest `max_fragment_size`: a full 16 KiB TLS plaintext record
/// plus its 5-byte header (`MAX_FRAGMENT_LEN + PACKET_OVERHEAD`).
const FULL_RECORD: usize = 16_384 + 5;

/// TLS 1.3 AES-GCM-only crypto provider for `provider`, for callers building
/// custom [`ClientConfig`] or [`ServerConfig`] values passed to
/// [`ClientSetup::from_config_using`] or [`ServerSetup::from_config_using`].
/// Fails when `provider` is not compiled in.
pub fn crypto_provider(provider: Provider) -> Result<Arc<CryptoProvider>, TlsError> {
    crypto(provider, false)
}

/// Ensure `provider` is compiled in and `crypto` allows only the two TLS 1.3
/// AES-GCM cipher suites that the record layer implements.
fn validate_aes_gcm_tls13(provider: Provider, crypto: &CryptoProvider) -> Result<(), TlsError> {
    if !provider.compiled() || crypto.cipher_suites.is_empty() {
        return Err(TlsError::Setup);
    }
    if crypto
        .cipher_suites
        .iter()
        .all(|s| is_supported_suite(s.suite(), false))
    {
        Ok(())
    } else {
        Err(TlsError::Setup)
    }
}

#[derive(Debug)]
struct NoTickets;

impl rustls::server::ProducesTickets for NoTickets {
    fn enabled(&self) -> bool {
        false
    }

    fn lifetime(&self) -> u32 {
        0
    }

    fn encrypt(&self, _plain: &[u8]) -> Option<Vec<u8>> {
        None
    }

    fn decrypt(&self, _cipher: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

fn parse_roots(der: &[&[u8]]) -> Result<RootCertStore, TlsError> {
    if der.is_empty() {
        return Err(TlsError::Setup);
    }
    let mut roots = RootCertStore::empty();
    for cert in der {
        roots
            .add(CertificateDer::from(cert.to_vec()))
            .map_err(|_| TlsError::Setup)?;
    }
    Ok(roots)
}

impl ClientSetup {
    /// Trust `roots` and present `chain` / `key` (PKCS#8 DER) for mutual TLS,
    /// with the preferred provider.
    pub fn with_roots_and_identity(
        roots: &[&[u8]],
        chain: &[&[u8]],
        key: &[u8],
    ) -> Result<ClientSetup, TlsError> {
        Self::with_roots_and_identity_using(Provider::preferred(), roots, chain, key)
    }

    /// As [`ClientSetup::with_roots_and_identity`], with `provider`. Fails
    /// when any root, certificate, or key is unusable, or `provider` is not
    /// compiled in.
    pub fn with_roots_and_identity_using(
        provider: Provider,
        roots: &[&[u8]],
        chain: &[&[u8]],
        key: &[u8],
    ) -> Result<ClientSetup, TlsError> {
        let roots = parse_roots(roots)?;
        let (chain, key) = parse_chain_and_key(chain, key)?;
        let crypto = crypto(provider, false)?;
        let config = ClientConfig::builder_with_provider(crypto)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| TlsError::Setup)?
            .with_root_certificates(roots)
            .with_client_auth_cert(chain, key)
            .map_err(|_| TlsError::Setup)?;
        Self::from_config_using(provider, config)
    }

    /// Wrap a caller-built `rustls::ClientConfig` (for custom verifiers,
    /// mutual TLS, or non-PKCS#8 keys) with the preferred provider for the
    /// record layer.
    ///
    /// Build the config with [`crypto_provider`]: only TLS 1.3 AES-GCM cipher
    /// suites are accepted, and a `max_fragment_size` other than `None` or a
    /// full record (`16_389`) is rejected. Secret extraction is enabled and
    /// session resumption and early data are disabled. The handshake runs on
    /// the config's own crypto provider, which [`ClientSetup::provider`] does
    /// not report.
    pub fn from_config(config: ClientConfig) -> Result<ClientSetup, TlsError> {
        Self::from_config_using(Provider::preferred(), config)
    }

    /// As [`ClientSetup::from_config`], with `provider` for the record layer.
    /// The handshake runs on the config's own crypto provider, which
    /// [`ClientSetup::provider`] does not report: build the config with
    /// [`crypto_provider`]`(provider)` so the two are the same.
    pub fn from_config_using(
        provider: Provider,
        mut config: ClientConfig,
    ) -> Result<ClientSetup, TlsError> {
        validate_aes_gcm_tls13(provider, config.crypto_provider())?;
        if config.max_fragment_size.is_some_and(|n| n != FULL_RECORD) {
            return Err(TlsError::Setup);
        }
        config.enable_secret_extraction = true;
        config.key_log = crate::handshake::keylog::wrap(config.key_log);
        config.enable_early_data = false;
        config.resumption = rustls::client::Resumption::disabled();
        Ok(ClientSetup(Arc::new(config), provider))
    }
}

impl ServerSetup {
    /// Present `chain` / `key` (PKCS#8 DER) and require client certificates
    /// signed by `client_roots` (DER), with the preferred provider.
    pub fn with_client_roots(
        chain: &[&[u8]],
        key: &[u8],
        client_roots: &[&[u8]],
    ) -> Result<ServerSetup, TlsError> {
        Self::with_client_roots_using(Provider::preferred(), chain, key, client_roots)
    }

    /// As [`ServerSetup::with_client_roots`], with `provider`. Fails when any
    /// certificate, key, or client root is unusable, or `provider` is not
    /// compiled in.
    pub fn with_client_roots_using(
        provider: Provider,
        chain: &[&[u8]],
        key: &[u8],
        client_roots: &[&[u8]],
    ) -> Result<ServerSetup, TlsError> {
        let (chain, key) = parse_chain_and_key(chain, key)?;
        let roots = parse_roots(client_roots)?;
        let crypto = crypto(provider, false)?;
        let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(roots),
            crypto.clone(),
        )
        .build()
        .map_err(|_| TlsError::Setup)?;
        let config = ServerConfig::builder_with_provider(crypto)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| TlsError::Setup)?
            .with_client_cert_verifier(verifier)
            .with_single_cert(chain, key)
            .map_err(|_| TlsError::Setup)?;
        Self::from_config_using(provider, config)
    }

    /// Wrap a caller-built `rustls::ServerConfig` (for mutual TLS, custom
    /// verifiers, or non-PKCS#8 keys) with the preferred provider for the
    /// record layer.
    ///
    /// Build the config with [`crypto_provider`]: only TLS 1.3 AES-GCM cipher
    /// suites are accepted, and a `max_fragment_size` other than `None` or a
    /// full record (`16_389`) is rejected. Secret extraction is enabled and
    /// server session resumption (session store, ticket issuer, and early
    /// data) is disabled. The handshake runs on the config's own crypto
    /// provider, which [`ServerSetup::provider`] does not report.
    pub fn from_config(config: ServerConfig) -> Result<ServerSetup, TlsError> {
        Self::from_config_using(Provider::preferred(), config)
    }

    /// As [`ServerSetup::from_config`], with `provider` for the record layer.
    /// The handshake runs on the config's own crypto provider, which
    /// [`ServerSetup::provider`] does not report: build the config with
    /// [`crypto_provider`]`(provider)` so the two are the same.
    pub fn from_config_using(
        provider: Provider,
        mut config: ServerConfig,
    ) -> Result<ServerSetup, TlsError> {
        validate_aes_gcm_tls13(provider, config.crypto_provider())?;
        if config.max_fragment_size.is_some_and(|n| n != FULL_RECORD) {
            return Err(TlsError::Setup);
        }
        config.enable_secret_extraction = true;
        config.key_log = crate::handshake::keylog::wrap(config.key_log);
        config.max_early_data_size = 0;
        config.send_tls13_tickets = 0;
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        config.ticketer = Arc::new(NoTickets);
        Ok(ServerSetup(Arc::new(config), provider))
    }
}
