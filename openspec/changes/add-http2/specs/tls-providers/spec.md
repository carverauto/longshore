## ADDED Requirements

### Requirement: Application protocol negotiation
`longshore_tls` SHALL let `ClientSetup` offer application protocols
through ALPN (RFC 7301), and `ServerSetup` select from the protocols a
client offers. A completed handshake SHALL report the protocol selected,
or none. `longshore_stream::Stream` SHALL pass that report to its owner.
A setup that offers no protocols SHALL behave exactly as setups do
without ALPN.

#### Scenario: Protocol selected
- **WHEN** a client offering `h2` and `http/1.1` connects to a server whose setup selects `h2`
- **THEN** both ends report `h2` once the handshake completes

#### Scenario: Nothing selected
- **WHEN** a client offering `h2` connects to a server that selects no protocol
- **THEN** the handshake completes and reports no protocol, and the owner decides whether to continue

#### Scenario: No protocols offered
- **WHEN** the HTTP/1.1 client connects with a setup that offers no protocols
- **THEN** its handshake and records are the same as before this requirement

#### Scenario: Every provider
- **WHEN** the negotiation tests run with each of `aws-lc`, `ring` and `rustls` compiled in
- **THEN** each reports the same selected protocol

### Requirement: Scatter open of received records
`longshore_tls` SHALL provide scatter open so a received TLS record that
straddles destinations can be opened into split destination slices
across `aws-lc`, `ring` and `rustls`, and `longshore_stream::Stream`
SHALL expose it to its owner. Because TLS 1.3 padding length is unknown
until the record is opened, the destination split (and choice between
single-destination AEAD open and scatter open) SHALL be chosen assuming
no padding, with every destination strictly within its writable free
space (never past it and never over lent bytes), and the connection
buffer SHALL hold at least a full record's plaintext. The TLS 1.3 inner
content-type byte, padding (and with `rustls` the tag) may land as
scratch in a destination's writable free space; once the tag verifies,
the split SHALL be corrected for the stripped type byte and padding so
bytes past the real content are neither lent nor counted as payload. A
record that fits in one destination's writable free space (with room for
the type byte, padding and, on `rustls`, tag) SHALL keep using the
existing AEAD open. With `aws-lc`, a straddling record SHALL be opened
with AWS-LC's streaming GCM through the EVP cipher interface
(`EVP_aes_128_gcm` / `EVP_aes_256_gcm`), with one `EVP_DecryptUpdate`
per destination writing to its own output pointer and `EVP_DecryptFinal`
verifying the tag, with no hand-written crypto and no post-decryption
copy; nothing written by an open SHALL be lent or acted on until the tag
verifies, and a failed tag SHALL be a fatal TLS error for the
connection. With `ring` and `rustls`, which decrypt only in place, every
received TLS byte is copied once: the existing open copies ciphertext
into the destination before opening in place, and a straddling record
SHALL be opened in place in the TLS staging buffer with its parts copied
out to their destinations (a documented provider exception alongside
`rustls`'s existing per-record allocation; principle 3 holds fully on
`aws-lc` only). Across all three providers, scatter open SHALL NOT
allocate once keys are set and SHALL report no plaintext if
authentication fails.

#### Scenario: AWS-LC streaming scatter open
- **WHEN** a sealed TLS 1.3 record straddling multiple destinations (such as two stream rings and the connection buffer for a frame header) is opened with `aws-lc` under `alloc_guard` after keys are set
- **THEN** `EVP_DecryptUpdate` writes each slice directly to its destination within writable free space, `EVP_DecryptFinal` verifies the tag before any byte is exposed, trailing padding and the content-type byte are stripped so bytes past the real content are not lent or counted, and no allocation is attempted

#### Scenario: Single-destination record keeps AEAD open
- **WHEN** a sealed TLS 1.3 record fits in one destination's writable free space (assuming no padding, with room for the type byte, padding and, on `rustls`, tag)
- **THEN** it is opened with the existing AEAD open rather than the streaming scatter path

#### Scenario: Padded record in the middle of a DATA payload
- **WHEN** a sealed TLS 1.3 record carrying zero padding has content that is entirely the middle of a DATA payload (with more payload remaining in the frame than the record holds)
- **THEN** the split is chosen assuming no padding within writable free space, the inner content-type byte, padding (and with `rustls` the tag) stay within writable free space without overwriting lent bytes, and once the tag verifies only the real content bytes are returned as payload

#### Scenario: Ring and rustls straddling record
- **WHEN** a sealed straddling TLS 1.3 record is opened with `ring` or `rustls` under `alloc_guard` after keys are set
- **THEN** the record is opened in place in the TLS staging buffer, its parts are copied out to their destinations, the resulting bytes across all destinations match `aws-lc`, and no allocation is attempted

#### Scenario: Tampered record with scatter open
- **WHEN** a byte of a sealed record or its tag is changed before scatter open, with any provider
- **THEN** opening fails with a fatal TLS error for the connection and no written byte is lent or acted on
