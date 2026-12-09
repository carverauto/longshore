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
`longshore_tls` SHALL provide scatter open so a received TLS record can
be opened into split destination slices across `aws-lc`, `ring` and
`rustls`, and `longshore_stream::Stream` SHALL expose it to its owner.
With `aws-lc`, opening SHALL write directly into the split destinations
in the cipher's own pass without copying plaintext afterward; with `ring`
and `rustls`, which decrypt only in place, opening SHALL decrypt in place
and distribute the plaintext across the split destinations. Across all
three providers, scatter open SHALL NOT allocate once keys are set and
SHALL report no plaintext if authentication fails.

#### Scenario: Split across destinations
- **WHEN** a sealed record is opened into two or more destination slices with `alloc_guard` sealed after keys are set
- **THEN** the bytes written across the slices equal the plaintext opened into one slice and no allocation is attempted

#### Scenario: Tampered record with scatter open
- **WHEN** a byte of a sealed record is changed before scatter open
- **THEN** opening fails and no plaintext is reported

#### Scenario: Every provider opens identically
- **WHEN** the scatter-open tests run with each of `aws-lc`, `ring` and `rustls` compiled in
- **THEN** each opens the same record to the same split bytes
