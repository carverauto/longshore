## MODIFIED Requirements

### Requirement: Seeded provider for the simulator
For the simulator only, `longshore_tls` SHALL offer a crypto provider
that wraps the AWS-LC provider and draws all handshake randomness and
its X25519 key-exchange keys from a seed, so that a handshake on the
simulator replayed with the same seed and inputs produces the same
bytes. It SHALL be compiled only under a feature of its own,
`seeded-tls`, which no feature of the `longshore` facade enables, and CI
SHALL check that no build of the facade has it on. What a stream keeps of
its handshake for a digest SHALL be compiled under the same feature only,
since it stands for the handshake's state only if its randomness is
seeded.

#### Scenario: Same seed, same handshake
- **WHEN** two handshakes on the simulator use the seeded provider with
  the same seed and see the same bytes from the peer
- **THEN** they send the same bytes

#### Scenario: Not in a production build
- **WHEN** the `longshore` facade is built with its default features or
  with every feature
- **THEN** `longshore_tls` is built without `seeded-tls`, and the CI
  check fails if it is not
