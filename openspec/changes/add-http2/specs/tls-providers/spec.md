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

### Requirement: Cipher contexts allocated at setup
Each direction that may open or seal a record in parts SHALL hold, with
the `aws-lc` provider, one AWS-LC `EVP_CIPHER_CTX` per AES-GCM suite,
each initialised with its cipher when the direction is set up. Setting
keys, changing suite and setting each record's nonce SHALL reuse those
contexts and SHALL NOT allocate, in Rust or in AWS-LC. Clearing a
direction SHALL overwrite each context's key schedule and GCM state
without freeing the context. The contexts SHALL be freed when the
direction is dropped.

#### Scenario: Keying allocates nothing
- **WHEN** a direction set up before the heap is sealed has keys set, changes from AES-128-GCM to AES-256-GCM, is cleared and is keyed again, with `alloc_guard` sealed and AWS-LC's allocator hooked to the same guard
- **THEN** no allocation is attempted

#### Scenario: Cleared keys are gone
- **WHEN** a direction is cleared
- **THEN** its contexts no longer hold the old key schedule, and a record sealed under the old keys no longer opens

### Requirement: Opening a record in parts
With the `aws-lc` provider, `longshore_tls` SHALL provide a record
opener that decrypts one record into destinations the caller chooses
one chunk at a time:
- `begin_open` SHALL check the record header, the ciphertext length and the record count, set the nonce, and take the header as additional data.
- `decrypt_chunk` SHALL decrypt the next part of the ciphertext into a destination slice the caller passes, and SHALL hold no borrow of the caller's buffers between calls.
- `finish` SHALL verify the tag. On success it SHALL return the record's content type and its real length, with the TLS 1.3 inner content-type byte and zero padding stripped, even when the padding spans destinations; for an alert record, it SHALL also return the alert's two bytes.
- If the tag fails, `finish` SHALL report the record as bad, and the caller SHALL treat nothing written by the opener as plaintext.

The opener SHALL know nothing of the protocol above it, and SHALL NOT
allocate. `longshore_stream::Stream` SHALL expose it to its owner. With
`ring` or `rustls`, a request to open in parts SHALL be refused with a
typed error.

#### Scenario: Any split gives the same plaintext
- **WHEN** a sealed record is opened once whole and again in parts split at any points, including a 9-byte part and a split inside the padding
- **THEN** the bytes written and the real length returned are the same, and no allocation is attempted

#### Scenario: Padding across destinations
- **WHEN** a record's real content ends in one destination and its inner type byte and zero padding continue into the next
- **THEN** `finish` returns the length of the real content and its content type

#### Scenario: Alert in parts
- **WHEN** a record holding an alert is opened in parts into a destination meant for other data
- **THEN** `finish` reports an alert and its description

#### Scenario: Tampered record
- **WHEN** any byte of the ciphertext or the tag is changed before the record is opened in parts
- **THEN** `finish` reports the record as bad

#### Scenario: Provider without it
- **WHEN** opening in parts is asked of a direction on `ring` or `rustls`
- **THEN** it is refused with a typed error, and the whole-record open still works

### Requirement: Sealing a record from parts
With the `aws-lc` provider, `longshore_tls` SHALL seal one record whose
content is taken, in order, from several slices, without first copying
them into one buffer, and without allocating. `longshore_stream::Stream`
SHALL expose a send that names its parts as spans of pool buffers. With
`ring` or `rustls`, a request to seal from parts SHALL be refused with a
typed error.

#### Scenario: Same record as a whole seal
- **WHEN** a record is sealed from a 9-byte part and a 16,375-byte part, and the same content is sealed whole
- **THEN** both records open to the same content, and sealing from parts attempts no allocation

#### Scenario: Parts from pool buffers
- **WHEN** a gathered send names a span of the send area and a span of a caller's registered buffer
- **THEN** one record is sent carrying both, and the caller's buffer is read, not copied
