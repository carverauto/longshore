## 1. TLS setup and validation (`longshore_tls`)
- [x] 1.1 Add `ClientSetup::with_roots_and_identity(_using)` and `ServerSetup::with_client_roots(_using)` for mutual TLS
- [x] 1.2 Add `crypto_provider`, `ClientSetup::from_config(_using)`, and `ServerSetup::from_config(_using)` validating TLS 1.3 AES-GCM suites and full-record `max_fragment_size`, enabling secret extraction, and disabling resumption, tickets, and early data
- [x] 1.3 Map `rustls::Error::NoCertificatesPresented` to `TlsError::BadCertificate`
- [x] 1.4 Split custom/mTLS constructors into `handshake/setup/custom.rs` and tests into `tests/tls/handshake/custom.rs`

## 2. Live TLS rotation (`longshore_tcp`)
- [x] 2.1 Add `set_tls`, `set_client`, and `set_server` on `KernelTransport` and `Net<KernelTransport<_>>` returning the previous setup
- [x] 2.2 Add simulation tests in `tests/tcp/tls/rotation.rs` covering mTLS rotation without disrupting open connections, retired CA rejection on both sides, and single-side rotation preserving the other side

## 3. Documentation and checks
- [x] 3.1 Update `docs/tcp.md` and rustdoc on setup, `provider()`, and rotation methods
- [x] 3.2 Run `cargo fmt`, `cargo clippy` (default, `--all-features`, `--no-default-features`), tests across providers, `scripts/license-headers.py --check`, and `openspec validate --strict`
