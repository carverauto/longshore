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
SHALL expose it to its owner. The connection buffer SHALL hold at least
a full record's plaintext. Opening SHALL keep using the existing AEAD
open only once the current frame's header and (when `PADDED`) its
`Pad Length` byte have already been consumed (so the next plaintext byte
is a data byte) and the remaining data bytes (excluding any HTTP/2
padding) cover the record (assuming no TLS padding) and fit in one
destination's writable free space (with room for the type byte, TLS
padding and, on `rustls`, tag); otherwise, including when a record
begins at a frame header or at a `PADDED` DATA frame's `Pad Length`
byte, or may otherwise straddle destinations (such as an embedded frame
header or HTTP/2 DATA padding), opening SHALL use scatter open. With
`aws-lc`, such a record SHALL be opened progressively with AWS-LC's
streaming GCM through the
EVP cipher interface (`EVP_aes_128_gcm` / `EVP_aes_256_gcm`), with one
`EVP_DecryptUpdate` per destination writing to its own output pointer
strictly within writable free space (never past it and never over lent
bytes, sized assuming no TLS padding) and `EVP_DecryptFinal` verifying
the tag, with no hand-written crypto and no post-decryption copy. A
frame header decrypted inside a record — and, for a `PADDED` DATA frame,
its `Pad Length` byte decrypted into the connection buffer — MAY be
parsed provisionally solely to choose subsequent destinations within
writable free space, directing only the data bytes (`frame length - 1 -
Pad Length`) to the stream's ring and trailing HTTP/2 padding to the
connection buffer; a header or `Pad Length` whose provisional parse
fails, or that names a closed stream or a stream without room in its
ring, SHALL send the rest of the record to the connection buffer.
All protocol action (errors, state changes, window and lending
accounting) SHALL wait until the tag verifies, and a failed tag SHALL
discard every write and end the connection with a fatal TLS error
(tampered bytes can only steer where decrypted bytes land within
writable free space, never over lent bytes, and nothing acts on them
before verification). The TLS 1.3 inner content-type byte, padding (and
with `rustls` the tag) may land as scratch in a destination's writable
free space; once the tag verifies, trailing padding and the type byte
SHALL be stripped so bytes past the real content are neither lent nor
counted as payload. With `ring` and `rustls`, which decrypt only in
place, every received TLS byte is copied once: the existing open copies
ciphertext into the destination before opening in place, and a
straddling record SHALL be opened in place in the TLS staging buffer
with its parts copied out to their destinations (a documented provider
exception alongside `rustls`'s existing per-record allocation; principle
3 holds fully on `aws-lc` only). Across all three providers, scatter
open SHALL NOT allocate once keys are set and SHALL report no plaintext
if authentication fails.

#### Scenario: AWS-LC streaming scatter open
- **WHEN** a sealed TLS 1.3 record holding the tail of one stream's DATA payload, an embedded 9-byte frame header, and the start of another stream's DATA payload is opened with `aws-lc` under `alloc_guard` after keys are set
- **THEN** `EVP_DecryptUpdate` writes the first stream's tail into its ring and the embedded header into the connection buffer, provisional parsing selects the second stream's ring within writable free space (or falls back to the connection buffer if the header fails to parse or that ring lacks room), `EVP_DecryptFinal` verifies the tag before any protocol action (errors, state changes, window or lending accounting) occurs, trailing padding and the content-type byte are stripped so bytes past the real content are not lent or counted, and no allocation is attempted

#### Scenario: Single-destination record keeps AEAD open
- **WHEN** the current frame's header and (when `PADDED`) its `Pad Length` byte have already been consumed so a sealed TLS 1.3 record begins on a data byte, and the remaining data bytes (excluding any HTTP/2 padding) cover the record (assuming no TLS padding) and fit in one destination's writable free space with room for the type byte, TLS padding and (on `rustls`) tag
- **THEN** it is opened with the existing AEAD open rather than the streaming scatter path

#### Scenario: Padded record in the middle of a DATA payload
- **WHEN** a sealed TLS 1.3 record carrying zero padding has content that is entirely the middle of a DATA frame's data bytes (with more data bytes remaining in the frame than the record holds, not counting any HTTP/2 padding)
- **THEN** destinations are chosen assuming no TLS padding within writable free space, the inner content-type byte, TLS padding (and with `rustls` the tag) stay within writable free space without overwriting lent bytes, and once the tag verifies only the real data bytes are returned as payload

#### Scenario: Padded HTTP/2 DATA frame over TLS
- **WHEN** a sealed TLS 1.3 record holds a `PADDED` HTTP/2 DATA frame, begins right at the 1-byte `Pad Length` (after the 9-byte header ended the previous record), or holds the end of its data bytes followed by trailing HTTP/2 padding, and is opened with any provider under `alloc_guard` after keys are set
- **THEN** scatter open is used rather than the single-destination AEAD open, the `Pad Length` byte (read provisionally on `aws-lc`) and trailing HTTP/2 padding land in the connection buffer and never enter the stream's ring, only the `frame length - 1 - Pad Length` data bytes land in the stream's ring, and no allocation is attempted

#### Scenario: Ring and rustls straddling record
- **WHEN** a sealed straddling TLS 1.3 record is opened with `ring` or `rustls` under `alloc_guard` after keys are set
- **THEN** the record is opened in place in the TLS staging buffer, its parts are copied out to their destinations, the resulting bytes across all destinations match `aws-lc`, and no allocation is attempted

#### Scenario: Tampered record with embedded frame header
- **WHEN** a sealed TLS 1.3 record containing an embedded frame header has a byte or its authentication tag tampered before scatter open, with any provider
- **THEN** on `aws-lc` provisional parsing steers writes only within writable free space (never over lent bytes) before `EVP_DecryptFinal` fails, on `ring` and `rustls` the AEAD check fails in the TLS staging buffer before anything is parsed or copied out, every write is discarded with no protocol action taken, and the connection ends with a fatal TLS error
