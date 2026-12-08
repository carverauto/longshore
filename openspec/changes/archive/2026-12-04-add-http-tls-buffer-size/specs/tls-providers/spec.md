## ADDED Requirements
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
