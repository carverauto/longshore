## ADDED Requirements
### Requirement: Live TLS rotation
`KernelTransport` and `Net<KernelTransport<_>>` SHALL allow replacing the TLS setup used for future handshakes while the set is running, returning the previous setup so the caller can drop it outside a sealed event loop. `set_client` and `set_server` SHALL replace one side without disturbing the other; `set_tls` SHALL replace both sides, turning off any side omitted from the new `Tls`. Connections already handshaking or established SHALL keep the setup they started with, while future handshakes (including a `connect_tls` still waiting on its TCP connect) SHALL use the new setup.

#### Scenario: Rotation leaves open connections alone
- **WHEN** the server and client rotate their TLS setups from CA 1 to CA 2 inside a sealed region while an established connection is open
- **THEN** the open connection keeps carrying frames undisturbed, a new connection presenting or expecting the retired CA 1 fails with a TLS error, and a new connection under CA 2 succeeds and carries frames

#### Scenario: Single-side rotation preserves the other side
- **WHEN** a `Net` configured with both client and server TLS setups calls `set_server` or `set_client` inside a sealed region
- **THEN** the previous setup for that side is returned, the rotated side uses the new setup for future handshakes, and the other side continues operating unchanged
