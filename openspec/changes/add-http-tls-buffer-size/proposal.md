# Change: Independent TLS staging buffer sizing for HTTP and S3 clients

## Why
Every HTTPS connection in `longshore_http_client` and `longshore_s3` uses two
per-connection TLS staging buffers (send and receive). Previously, both
buffers were always sized to `buffer_size` in the large buffer pool, so an S3
client with large object buffers (such as 8 MiB) duplicated two full
object-sized buffers per connection even though TLS record staging only needs
at least two full TLS records. Allowing `tls_buffer_size` to be configured
independently lets callers place TLS staging buffers in `Limits::aligned_buffers`
without inflating per-connection memory or changing object `buffer_size`.

## What Changes
- `longshore_stream`:
  - Export `TLS_BUFFER_MIN` (`2 * (16384 + 22 + 256) = 33_324` bytes) and use
    it in `Stream::with_tls_buffers`.
  - Check in `Stream::start_handshake` that both TLS staging buffers are at
    least the configured capacity, returning `Step::Tls(TlsError::Setup)`
    otherwise.
- `longshore_http_client`:
  - Re-export `TLS_BUFFER_MIN`.
  - Add `ClientConfigBuilder::tls_buffer_size(u32)`,
    `ClientConfig::tls_buffer_size()`, `ClientConfigError::TlsBufferSize`
    (marking `ClientConfigError` `#[non_exhaustive]`), and
    `Client::try_with_tls`.
  - Default `tls_buffer_size` to `buffer_size`, derive default `tls_batch`
    from `tls_buffer_size` capped at `TLS_BATCH_DEFAULT_MAX`, and pass
    `cfg.tls_buffer_size()` to `Stream::with_tls_buffers`.
- `longshore_s3`:
  - Add `Builder::tls_buffer_size(u32)` validating that the value is at least
    `TLS_BUFFER_MIN` and at most 1 GiB.
  - When `tls` is enabled and `tls_buffer_size` is set, allocate the
    `2 * connections` TLS staging buffers in `Limits::aligned_buffers` at the
    page-rounded size while leaving `buffer_size` unchanged for object bodies
    in `Limits::buffers`. Leave the default layout unchanged when unset.

## Impact
- Affected specs: `tls-providers` (one requirement added), `high-level-client`
  (one requirement added).
- Affected code: `crates/longshore_stream/src/{error.rs,lib.rs,stream.rs}`,
  `crates/longshore_http_client/src/client{,.rs,/client_config.rs,/client_config_builder.rs,/client_config_error.rs,/consts.rs}`,
  `crates/longshore_s3/src/client/threads{,.rs,/run.rs,/setters.rs}`.
- First principles: all buffers remain preallocated in registered backend
  pools at setup with zero allocations on the data path.
