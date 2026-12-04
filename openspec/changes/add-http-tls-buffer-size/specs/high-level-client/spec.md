## ADDED Requirements
### Requirement: Independent TLS staging buffer size
The high-level client builder SHALL provide `tls_buffer_size(bytes)` to size
each HTTPS connection's send and receive TLS staging buffers independently of
the object body `buffer_size`. It SHALL refuse values below `TLS_BUFFER_MIN`
or values that cannot round up to a `Limits::PAGE` boundary within `u32`.
When TLS is enabled and `tls_buffer_size` is set, each I/O thread SHALL
allocate its `2 * connections` TLS staging buffers in `Limits::aligned_buffers`
at the page-rounded size and SHALL keep the configured `buffer_size` for
object bodies; when unset, HTTPS SHALL keep its existing large-buffer layout.

#### Scenario: Explicit TLS staging buffer size keeps object buffer size
- **WHEN** an HTTPS client is built with `buffer_size(8192)` and `tls_buffer_size(40_001)`
- **THEN** the build succeeds, `2 * connections` TLS staging buffers are placed in `Limits::aligned_buffers` rounded up to a page boundary, and `client.buffer_size()` remains `8192`

#### Scenario: Invalid TLS staging buffer size refused
- **WHEN** a client builder is given `tls_buffer_size` below `TLS_BUFFER_MIN` or `u32::MAX` (overflowing page alignment)
- **THEN** building fails with `BuildError::Setting`
