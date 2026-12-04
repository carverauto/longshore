// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Client and server configuration, built once at initialization, each for
//! one [`Provider`].

use super::TlsError;
use crate::provider::Provider;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use std::sync::Arc;

#[cfg(feature = "aws-lc")]
fn aws_lc() -> Option<CryptoProvider> {
    Some(rustls::crypto::aws_lc_rs::default_provider())
}

#[cfg(not(feature = "aws-lc"))]
fn aws_lc() -> Option<CryptoProvider> {
    None
}

#[cfg(any(feature = "ring", feature = "rustls"))]
fn ring() -> Option<CryptoProvider> {
    Some(rustls::crypto::ring::default_provider())
}

#[cfg(not(any(feature = "ring", feature = "rustls")))]
fn ring() -> Option<CryptoProvider> {
    None
}

/// TLS 1.3 with the two AES-GCM suites and nothing else, AES-128 first, from
/// rustls's provider for `provider`: AWS-LC's, or ring's for both the ring
/// and the rustls record layers. With `aes128_only`, just the suite every
/// TLS 1.3 peer must implement. Fails when the provider is not compiled in.
fn crypto(provider: Provider, aes128_only: bool) -> Result<Arc<CryptoProvider>, TlsError> {
    if !provider.compiled() {
        return Err(TlsError::Setup);
    }
    let p = match provider {
        Provider::AwsLc => aws_lc(),
        Provider::Ring | Provider::Rustls => ring(),
    }
    .ok_or(TlsError::Setup)?;
    Ok(restrict(p, aes128_only))
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "rustls::CipherSuite is foreign and non_exhaustive: every other suite is unsupported"
)]
fn is_supported_suite(suite: rustls::CipherSuite, aes128_only: bool) -> bool {
    match suite {
        rustls::CipherSuite::TLS13_AES_128_GCM_SHA256 => true,
        rustls::CipherSuite::TLS13_AES_256_GCM_SHA384 => !aes128_only,
        _ => false,
    }
}

/// `p` with the two AES-GCM suites and nothing else, AES-128 first; with
/// `aes128_only`, just AES-128.
fn restrict(mut p: CryptoProvider, aes128_only: bool) -> Arc<CryptoProvider> {
    p.cipher_suites
        .retain(|s| is_supported_suite(s.suite(), aes128_only));
    p.cipher_suites
        .sort_by_key(|s| s.suite() != rustls::CipherSuite::TLS13_AES_128_GCM_SHA256);
    Arc::new(p)
}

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

fn parse_chain_and_key(
    chain: &[&[u8]],
    key: &[u8],
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), TlsError> {
    if chain.is_empty() {
        return Err(TlsError::Setup);
    }
    let chain = chain
        .iter()
        .map(|c| CertificateDer::from(c.to_vec()))
        .collect();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.to_vec()));
    Ok((chain, key))
}

fn public_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

/// Client configuration, built once at initialization. A clone shares it.
#[derive(Clone)]
pub struct ClientSetup(Arc<ClientConfig>, Provider);

impl ClientSetup {
    /// Trust the Mozilla root set compiled in through `webpki-roots`, with
    /// the preferred provider ([`Provider::preferred`]).
    pub fn with_public_roots() -> ClientSetup {
        Self::preferred(public_roots(), false)
    }

    /// As [`ClientSetup::with_public_roots`], but offering only AES-128-GCM,
    /// the faster of the two suites and the one TLS 1.3 requires every peer
    /// to support.
    pub fn with_public_roots_aes128() -> ClientSetup {
        Self::preferred(public_roots(), true)
    }

    /// Trust exactly these DER-encoded certificates as roots, with the
    /// preferred provider.
    pub fn with_roots(der: &[&[u8]]) -> Result<ClientSetup, TlsError> {
        Self::with_roots_using(Provider::preferred(), der)
    }

    /// The public roots with `provider`; with `aes128_only`, offering only
    /// AES-128-GCM. Fails when the provider is not compiled in.
    pub fn with_public_roots_using(
        provider: Provider,
        aes128_only: bool,
    ) -> Result<ClientSetup, TlsError> {
        Self::build(provider, public_roots(), aes128_only)
    }

    /// These DER-encoded certificates as roots, with `provider`. Fails when
    /// a certificate is unusable or the provider is not compiled in.
    pub fn with_roots_using(provider: Provider, der: &[&[u8]]) -> Result<ClientSetup, TlsError> {
        let mut roots = RootCertStore::empty();
        for cert in der {
            roots
                .add(CertificateDer::from(cert.to_vec()))
                .map_err(|_| TlsError::Setup)?;
        }
        Self::build(provider, roots, false)
    }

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
    /// mutual TLS, or non-PKCS#8 keys) with the preferred provider.
    ///
    /// Build the config with [`crypto_provider`]: only TLS 1.3 AES-GCM cipher
    /// suites are accepted; early data and custom `max_fragment_size` limits
    /// are rejected. Secret extraction is enabled and session resumption is
    /// disabled.
    pub fn from_config(config: ClientConfig) -> Result<ClientSetup, TlsError> {
        Self::from_config_using(Provider::preferred(), config)
    }

    /// As [`ClientSetup::from_config`], with `provider`.
    pub fn from_config_using(
        provider: Provider,
        mut config: ClientConfig,
    ) -> Result<ClientSetup, TlsError> {
        validate_aes_gcm_tls13(provider, config.crypto_provider())?;
        if config.enable_early_data || config.max_fragment_size.is_some() {
            return Err(TlsError::Setup);
        }
        config.enable_secret_extraction = true;
        config.resumption = rustls::client::Resumption::disabled();
        Ok(ClientSetup(Arc::new(config), provider))
    }

    /// The provider whose handshake and records this configuration uses.
    pub fn provider(&self) -> Provider {
        self.1
    }

    pub(super) fn config(&self) -> Arc<ClientConfig> {
        self.0.clone()
    }

    #[expect(
        clippy::expect_used,
        reason = "the preferred provider is compiled in and supports TLS 1.3"
    )]
    fn preferred(roots: RootCertStore, aes128_only: bool) -> ClientSetup {
        Self::build(Provider::preferred(), roots, aes128_only)
            .expect("the preferred provider is compiled in")
    }

    fn build(
        provider: Provider,
        roots: RootCertStore,
        aes128_only: bool,
    ) -> Result<ClientSetup, TlsError> {
        Self::build_from(crypto(provider, aes128_only)?, provider, roots)
    }

    /// These DER-encoded certificates as roots, every random of the
    /// handshake drawn from the calling thread's seeded sequence
    /// ([`crate::seeded::seed`]). For the simulator's explorations only.
    #[cfg(feature = "seeded-tls")]
    pub fn seeded(der: &[&[u8]]) -> Result<ClientSetup, TlsError> {
        let mut roots = RootCertStore::empty();
        for cert in der {
            roots
                .add(CertificateDer::from(cert.to_vec()))
                .map_err(|_| TlsError::Setup)?;
        }
        let crypto = restrict(crate::seeded::seeded_provider(), false);
        Self::build_from(crypto, Provider::AwsLc, roots)
    }

    fn build_from(
        crypto: Arc<CryptoProvider>,
        provider: Provider,
        roots: RootCertStore,
    ) -> Result<ClientSetup, TlsError> {
        let mut config = ClientConfig::builder_with_provider(crypto)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| TlsError::Setup)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.enable_secret_extraction = true;
        // No tickets are stored: every connection does a full handshake.
        config.resumption = rustls::client::Resumption::disabled();
        Ok(ClientSetup(Arc::new(config), provider))
    }
}

/// Server configuration, built once at initialization. A clone shares it.
#[derive(Clone)]
pub struct ServerSetup(Arc<ServerConfig>, Provider);

impl ServerSetup {
    /// `chain` is the certificate chain, leaf first; `key` is its PKCS#8
    /// private key. Both DER. The preferred provider.
    pub fn new(chain: &[&[u8]], key: &[u8]) -> Result<ServerSetup, TlsError> {
        Self::new_using(Provider::preferred(), chain, key)
    }

    /// As [`ServerSetup::new`], with `provider`. Fails when the provider is
    /// not compiled in.
    pub fn new_using(
        provider: Provider,
        chain: &[&[u8]],
        key: &[u8],
    ) -> Result<ServerSetup, TlsError> {
        let (chain, key) = parse_chain_and_key(chain, key)?;
        let config = Self::config_from(crypto(provider, false)?, chain, key)?;
        Ok(ServerSetup(Arc::new(config), provider))
    }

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
    /// verifiers, or non-PKCS#8 keys) with the preferred provider.
    ///
    /// Build the config with [`crypto_provider`]: only TLS 1.3 AES-GCM cipher
    /// suites are accepted; early data and custom `max_fragment_size` limits
    /// are rejected. Secret extraction is enabled and server session
    /// resumption (session store and ticket issuer) is disabled.
    pub fn from_config(config: ServerConfig) -> Result<ServerSetup, TlsError> {
        Self::from_config_using(Provider::preferred(), config)
    }

    /// As [`ServerSetup::from_config`], with `provider`.
    pub fn from_config_using(
        provider: Provider,
        mut config: ServerConfig,
    ) -> Result<ServerSetup, TlsError> {
        validate_aes_gcm_tls13(provider, config.crypto_provider())?;
        if config.max_early_data_size != 0 || config.max_fragment_size.is_some() {
            return Err(TlsError::Setup);
        }
        config.enable_secret_extraction = true;
        config.send_tls13_tickets = 0;
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        config.ticketer = Arc::new(NoTickets);
        Ok(ServerSetup(Arc::new(config), provider))
    }

    /// As [`ServerSetup::new`], every random of the handshake drawn from
    /// the calling thread's seeded sequence ([`crate::seeded::seed`]), and
    /// nothing kept from one connection to the next: no tickets, no
    /// session store. For the simulator's explorations only.
    #[cfg(feature = "seeded-tls")]
    pub fn seeded(chain: &[&[u8]], key: &[u8]) -> Result<ServerSetup, TlsError> {
        let chain: Vec<CertificateDer<'static>> = chain
            .iter()
            .map(|c| CertificateDer::from(c.to_vec()))
            .collect();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.to_vec()));
        let crypto = restrict(crate::seeded::seeded_provider(), false);
        let mut config = Self::config_from(crypto, chain, key)?;
        config.send_tls13_tickets = 0;
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        Ok(ServerSetup(Arc::new(config), Provider::AwsLc))
    }

    fn config_from(
        crypto: Arc<CryptoProvider>,
        chain: Vec<CertificateDer<'static>>,
        key: PrivateKeyDer<'static>,
    ) -> Result<ServerConfig, TlsError> {
        let mut config = ServerConfig::builder_with_provider(crypto)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| TlsError::Setup)?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .map_err(|_| TlsError::Setup)?;
        config.enable_secret_extraction = true;
        Ok(config)
    }

    /// The provider whose handshake and records this configuration uses.
    pub fn provider(&self) -> Provider {
        self.1
    }

    pub(super) fn config(&self) -> Arc<ServerConfig> {
        self.0.clone()
    }
}
