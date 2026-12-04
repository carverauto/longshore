## ADDED Requirements
### Requirement: Mutual TLS client and server setups
`longshore_tls` SHALL provide constructors for mutual TLS: `ClientSetup::with_roots_and_identity` (and `_using`) trusting DER roots and presenting a DER certificate chain and PKCS#8 key, and `ServerSetup::with_client_roots` (and `_using`) requiring client certificates signed by DER client roots. A missing or untrusted client certificate SHALL fail the handshake with `TlsError::BadCertificate`.

#### Scenario: Client certificate admitted
- **WHEN** a client configured with `ClientSetup::with_roots_and_identity` presents a certificate signed by a root in the server's `ServerSetup::with_client_roots`
- **THEN** the handshake completes and traffic keys install into the record layer in both directions

#### Scenario: Client certificate refused
- **WHEN** a client presents no certificate or a certificate signed by a CA outside the server's `ServerSetup::with_client_roots`
- **THEN** the handshake fails with `TlsError::BadCertificate`

### Requirement: Custom rustls configurations
`longshore_tls` SHALL provide `crypto_provider(Provider)` returning a TLS 1.3 AES-GCM-only `rustls::crypto::CryptoProvider`, and `ClientSetup::from_config` / `ServerSetup::from_config` (and `_using`) accepting caller-built `rustls` configs. Custom constructors SHALL refuse a config whose provider is not compiled in, offers any cipher suite outside TLS 1.3 AES-128-GCM and AES-256-GCM, or sets `max_fragment_size` to any value other than `None` or a full record (`16_389`). They SHALL accept configs regardless of early-data settings, enable secret extraction, and disable session resumption, ticket issuance, and early data.

#### Scenario: Custom config with an unsupported suite refused
- **WHEN** a `ClientConfig` or `ServerConfig` built with a provider offering cipher suites outside TLS 1.3 AES-GCM (such as ChaCha20-Poly1305) is passed to `from_config`
- **THEN** setup fails with `TlsError::Setup`

#### Scenario: Custom config with AES-GCM and full-record fragment size accepted
- **WHEN** a `ClientConfig` or `ServerConfig` built over `crypto_provider` sets early data or `max_fragment_size = Some(16_389)` and is passed to `from_config`
- **THEN** setup succeeds, resumption and early data are disabled, and a handshake completes cleanly

#### Scenario: Custom config with a reduced fragment limit refused
- **WHEN** a `ClientConfig` or `ServerConfig` sets `max_fragment_size` to a value smaller than `16_389` (or larger than rustls allows) and is passed to `from_config`
- **THEN** setup fails with `TlsError::Setup`
