# Change: Mutual TLS, custom rustls configs, and live TLS rotation

## Why
Peer-to-peer protocols built on `longshore::tcp` need mutual TLS, custom
`rustls` configurations (such as custom peer verifiers or non-PKCS#8 keys),
and live rotation of certificates and trust roots without tearing down the
event loop or established connections. Today `longshore_tls` supports only
server-authenticated TLS with PKCS#8 keys, and `longshore_tcp` fixes its
`Tls` setup when `KernelTransport` is built.

## What Changes
- `longshore_tls::handshake`:
  - `ClientSetup::with_roots_and_identity` / `with_roots_and_identity_using`
    and `ServerSetup::with_client_roots` / `with_client_roots_using` for
    mutual TLS over DER certificates and PKCS#8 keys.
  - `crypto_provider(Provider)` returning a TLS 1.3 AES-GCM-only `rustls`
    `CryptoProvider` for callers building custom configs.
  - `ClientSetup::from_config` / `from_config_using` and
    `ServerSetup::from_config` / `from_config_using` wrapping caller-built
    `rustls` configs, validating that only TLS 1.3 AES-GCM suites are offered
    and that `max_fragment_size` is `None` or a full record (`16_389`),
    enabling secret extraction, and disabling session resumption, tickets,
    and early data so rotated trust roots take effect immediately.
  - Map `rustls::Error::NoCertificatesPresented` to `TlsError::BadCertificate`.
- `longshore_tcp`:
  - `KernelTransport::set_tls` / `Net::set_tls` to replace both sides of the
    TLS setup and return the previous `Tls` for dropping outside a sealed
    event loop.
  - `KernelTransport::set_client` / `set_server` and `Net::set_client` /
    `set_server` to rotate one side without turning off the other.
- `docs/tcp.md`: document mutual TLS, custom configs, and live rotation.

## Impact
- Affected specs: `tls-providers` (two requirements added), `tcp-connections`
  (one requirement added).
- Affected code: `crates/longshore_tls/src/handshake.rs`,
  `crates/longshore_tls/src/handshake/setup.rs`,
  `crates/longshore_tls/src/handshake/setup/custom.rs`,
  `crates/longshore_tcp/src/kernel.rs`,
  `crates/longshore_tcp/src/kernel/secure.rs`,
  `crates/longshore_tcp/src/net/secure.rs`, `docs/tcp.md`.
- First principles: no allocation on the data path; `set_tls`, `set_client`,
  and `set_server` return the previous setup so callers drop it outside a
  sealed event loop.
