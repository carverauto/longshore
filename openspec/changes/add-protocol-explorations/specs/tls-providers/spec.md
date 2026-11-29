## ADDED Requirements

### Requirement: Seeded provider for the simulator
For the simulator only, `longshore_tls` SHALL offer a crypto provider
that wraps the configured provider and draws all handshake randomness
from a seed, so that a handshake on the simulator replayed with the same
seed and inputs produces the same bytes. It SHALL be compiled only under
the `sim` feature or the crate's own tests, and no build without `sim`
SHALL contain it; CI SHALL check this.

#### Scenario: Same seed, same handshake
- **WHEN** two handshakes on the simulator use the seeded provider with
  the same seed and see the same bytes from the peer
- **THEN** they send the same bytes

#### Scenario: Not in a production build
- **WHEN** `longshore_tls` is built without the `sim` feature
- **THEN** the seeded provider is not part of the build, and the CI
  check fails if it is
