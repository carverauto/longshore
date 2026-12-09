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
