## 1. Stream and HTTP client (`longshore_stream`, `longshore_http_client`)
- [x] 1.1 Export `TLS_BUFFER_MIN` from `longshore_stream` and re-export from `longshore_http_client::client`
- [x] 1.2 Add `ClientConfigBuilder::tls_buffer_size`, `ClientConfig::tls_buffer_size`, and `ClientConfigError::TlsBufferSize`, deriving default `tls_batch` from `tls_buffer_size`
- [x] 1.3 Wire `Client::with_tls` to pass `cfg.tls_buffer_size()` into `Stream::with_tls_buffers`
- [x] 1.4 Add config validation tests (`tests/http/client_config.rs`) and simulated HTTPS transfer test with smaller TLS buffers in `Limits::aligned_buffers` (`tests/http/https/buffer_size.rs`)

## 2. High-level S3 client (`longshore_s3`)
- [x] 2.1 Add `Builder::tls_buffer_size` validating `TLS_BUFFER_MIN` and `Limits::PAGE` alignment overflow
- [x] 2.2 Place `2 * connections` TLS staging buffers in `Limits::aligned_buffers` when `tls` and `tls_buffer_size` are set, preserving configured `buffer_size` for object bodies and forwarding `tls_buffer_size` to `http::ClientConfigBuilder`
- [x] 2.3 Add builder validation and build tests in `crates/longshore_s3/tests/client/builder.rs`

## 3. Checks
- [x] 3.1 Run `cargo fmt`, `cargo clippy` (default, `--all-features`, `--no-default-features`), tests across providers, `scripts/license-headers.py --check`, and `openspec validate --all --strict`
