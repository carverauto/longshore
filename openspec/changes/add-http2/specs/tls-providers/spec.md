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
SHALL expose it to its owner. A record whose content, inner content-type
byte and padding lie wholly in one destination with room SHALL keep
using the existing AEAD open. With `aws-lc`, a straddling record —
including directing the TLS 1.3 inner content-type byte and padding into
the connection buffer so they never touch a stream's ring — SHALL be
opened with AWS-LC's streaming GCM through the EVP cipher interface
(`EVP_aes_128_gcm` / `EVP_aes_256_gcm`), with one `EVP_DecryptUpdate`
per destination writing to its own output pointer and `EVP_DecryptFinal`
verifying the tag, with no hand-written crypto and no post-decryption
copy; nothing written by an open SHALL be lent or acted on until the tag
verifies, and a failed tag SHALL be a fatal TLS error for the
connection. With `ring` and `rustls`, which have no streaming
scatter-open interface, a straddling record SHALL be opened in place in
the TLS staging buffer and only the parts belonging to other
destinations SHALL be copied out (a documented provider exception
alongside `rustls`'s existing per-record allocation). Across all three
providers, scatter open SHALL NOT allocate once keys are set and SHALL
report no plaintext if authentication fails.

#### Scenario: AWS-LC streaming scatter open
- **WHEN** a sealed TLS 1.3 record straddling multiple destinations (such as stream rings and the connection buffer for a frame header plus the inner content-type byte and padding) is opened with `aws-lc` under `alloc_guard` after keys are set
- **THEN** `EVP_DecryptUpdate` writes each slice directly to its destination, the inner content-type byte and padding land only in the connection buffer without touching any stream ring, `EVP_DecryptFinal` verifies the tag before any byte is exposed, and no allocation is attempted

#### Scenario: Single-destination record keeps AEAD open
- **WHEN** a sealed TLS 1.3 record's content, inner content-type byte and padding lie wholly in one destination with room
- **THEN** it is opened with the existing AEAD open rather than the streaming scatter path

#### Scenario: Ring and rustls straddling record
- **WHEN** a sealed straddling TLS 1.3 record is opened with `ring` or `rustls` under `alloc_guard` after keys are set
- **THEN** the record is opened in place in the TLS staging buffer, only the parts belonging to other destinations are copied out, the resulting bytes across all destinations match `aws-lc`, and no allocation is attempted

#### Scenario: Tampered record with scatter open
- **WHEN** a byte of a sealed record or its tag is changed before scatter open, with any provider
- **THEN** opening fails with a fatal TLS error for the connection and no written byte is lent or acted on
