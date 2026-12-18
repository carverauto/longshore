# tls-providers Specification

## Purpose
Which library protects HTTPS: AWS-LC (the default), ring, or rustls's own
record layer, each a Cargo feature, chosen per client when several are
compiled in, or none for a plain build. Measurements:
`bench/results/m29-tls-providers.md`.
## Requirements
### Requirement: Provider features
`longshore` and the crates beneath it SHALL offer three TLS provider
features, `aws-lc`, `ring` and `rustls`, with `aws-lc` on by default and
`tls` turning on `aws-lc`. `aws-lc` and `ring` SHALL seal and open records
in longshore's record layer with that library and handshake with rustls's
provider for the same library; `rustls` SHALL seal and open records with
rustls's own record encryption and handshake with rustls's ring provider.

#### Scenario: Ring only
- **WHEN** the dependencies of `longshore` are listed with default features off and `ring` on, leaving out those used only by tests
- **THEN** the list holds `longshore_tls`, `rustls` and `ring`, and neither `aws-lc-sys` nor `aws-lc-rs`

#### Scenario: rustls only
- **WHEN** the dependencies of `longshore` are listed with default features off and `rustls` on, leaving out those used only by tests
- **THEN** the list holds `longshore_tls`, `rustls` and `ring`, and neither `aws-lc-sys` nor `aws-lc-rs`

#### Scenario: Default build unchanged
- **WHEN** `longshore` is built with its default features
- **THEN** TLS records are sealed and opened with AWS-LC and the handshake uses rustls's AWS-LC provider

### Requirement: Provider chosen by the client
When several providers are compiled in, the client builder SHALL let the
caller choose one, and SHALL use the first compiled in of AWS-LC, ring and
rustls when none is chosen. Choosing a
provider that is not compiled in SHALL fail the build of the client with an
error that names the provider.

#### Scenario: Ring chosen with several compiled in
- **WHEN** a client is built with TLS on and ring chosen, in a build with all three features
- **THEN** its connections seal and open records with ring and handshake with rustls's ring provider

#### Scenario: Default with only ring compiled in
- **WHEN** a client is built with TLS on and no provider chosen, in a build with only `ring`
- **THEN** it uses ring

#### Scenario: Provider not compiled in
- **WHEN** a client in a build without `aws-lc` is configured with AWS-LC chosen
- **THEN** building the client fails with an error that names `aws-lc`

### Requirement: Same records from either provider
Records sealed with one provider SHALL open with each other, and all SHALL
produce identical records for the same keys, sequence numbers and contents,
for AES-128-GCM and AES-256-GCM.

#### Scenario: Cross-provider round trip
- **WHEN** records of 1, 255, 256, 4,096 and 16,384 bytes are sealed with each provider
- **THEN** the sealed bytes are equal and each opens with every other provider to the same contents and type

#### Scenario: Tampered record
- **WHEN** a byte of a sealed record is changed before opening, with either provider
- **THEN** opening fails and no plaintext is reported

### Requirement: Allocation per record by provider
With `aws-lc` and `ring`, sealing and opening records SHALL NOT allocate
once the keys are set. With `rustls`, opening SHALL NOT allocate, and the
allocation rustls makes for each sealed record SHALL happen inside the
sanctioned allocation exception.

#### Scenario: Ring under the allocation guard
- **WHEN** a TLS connection using ring sends and receives application data under `alloc_guard` after the handshake
- **THEN** no allocation is reported

#### Scenario: rustls under the allocation guard
- **WHEN** a TLS connection using rustls sends and receives application data under `alloc_guard` after the handshake
- **THEN** the run completes without the guard aborting

### Requirement: Seeded provider for the simulator
For the simulator only, `longshore_tls` SHALL offer a crypto provider
that wraps the AWS-LC provider and draws all handshake randomness and
its X25519 key-exchange keys from a seed, so that a handshake on the
simulator replayed with the same seed and inputs produces the same
bytes. It SHALL be compiled only under a feature of its own,
`seeded-tls`, which no feature of the `longshore` facade enables, and CI
SHALL check that no build of the facade has it on. What a stream keeps of
its handshake for a digest SHALL be compiled under the same feature only,
since it stands for the handshake's state only if its randomness is
seeded.

#### Scenario: Same seed, same handshake
- **WHEN** two handshakes on the simulator use the seeded provider with
  the same seed and see the same bytes from the peer
- **THEN** they send the same bytes

#### Scenario: Not in a production build
- **WHEN** the `longshore` facade is built with its default features or
  with every feature
- **THEN** `longshore_tls` is built without `seeded-tls`, and the CI
  check fails if it is not

### Requirement: Independently sized HTTPS TLS staging buffers
`longshore_stream` SHALL export `TLS_BUFFER_MIN` (two full-size protected TLS
records with maximum RFC 8446 padding allowance) and SHALL fail
`Stream::start_handshake` with `TlsError::Setup` if either configured TLS
staging buffer is smaller than its declared capacity. `longshore_http_client`
SHALL let callers configure `ClientConfigBuilder::tls_buffer_size`
independently of `buffer_size`, SHALL mark `ClientConfigError` as
`#[non_exhaustive]`, and SHALL provide `Client::try_with_tls` to reject a
defaulted `tls_buffer_size` below `TLS_BUFFER_MIN` with
`ClientConfigError::TlsBufferSize` without panicking. `ClientConfigBuilder::build`
SHALL default `tls_buffer_size` to `buffer_size`, SHALL derive default
`tls_batch` from `tls_buffer_size` capped at `TLS_BATCH_DEFAULT_MAX`, and SHALL
reject any explicit `tls_buffer_size` below `TLS_BUFFER_MIN` with
`ClientConfigError::TlsBufferSize`. An HTTPS client whose TLS staging buffers
lie in a smaller pool class than its body buffers SHALL transfer bodies larger
than `tls_buffer_size` with zero allocations after the handshake.

#### Scenario: Smaller TLS staging buffers transfer larger bodies
- **WHEN** an HTTPS `Client` is configured with `buffer_size` of 256 KiB and `tls_buffer_size` of 40 KiB in `Limits::aligned_buffers`, and puts then gets a 200 KiB body under simulated short sends and partial receives
- **THEN** both requests succeed with identical bytes and no allocations outside the handshake

#### Scenario: TLS staging buffer smaller than two records refused
- **WHEN** `ClientConfigBuilder::tls_buffer_size` is set below `TLS_BUFFER_MIN`
- **THEN** `build` returns `Err(ClientConfigError::TlsBufferSize)`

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

