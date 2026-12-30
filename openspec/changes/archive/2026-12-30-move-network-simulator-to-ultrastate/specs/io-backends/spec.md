## MODIFIED Requirements

### Requirement: The simulator is a crate
The simulator SHALL be the crate `longshore_sim`, `publish = false`. A published crate SHALL name
it only under `[dev-dependencies]` by path, and no Cargo feature SHALL bring the simulator into a
crate. `longshore_sim` SHALL delegate its disk, chooser, packet link, and plain socket/datagram
simulation to `ultrastate_sim`, retaining only Longshore's `Io`/`Engine`/`World` adapter, zero-copy
receive `Area`, and armed operations (wired through `ultrastate_sim::Sockets`'s two-phase hooks).
Its `SimIo` SHALL hand on every method of `Io` to the engine, those with a default body included,
and a lint SHALL check that. A program outside the workspace can name the crate as a git
dependency on this repository, together with Longshore's other crates from there.

#### Scenario: Published crates free of it
- **WHEN** a published crate is packaged
- **THEN** its manifest names neither `longshore_sim` nor `ultrastate_sim`, and the package
  verifies

#### Scenario: A method not handed on
- **WHEN** `SimIo` leaves out a method of `Io` that has a default body
- **THEN** clippy fails and names the method

#### Scenario: Used from another repository
- **WHEN** a crate in another repository names `longshore_sim` and `longshore_common` as git
  dependencies on this repository
- **THEN** it builds and runs its tests on the simulator

## ADDED Requirements

### Requirement: Shared network simulator and packet link from UltraState
`ultrastate_sim` SHALL supply `PacketLink` and the underlying stream/datagram socket state machine,
routes, cuts, packet-boundary marks, and two-phase armed/zero-copy hooks, at the same UltraState
`main` commit in `Cargo.lock` and `fuzz/Cargo.lock` as the simulated disk and `ultrastate_sweep`
(preserving Longshore's `rust-version = "1.89"`). `longshore_sim` SHALL NOT keep a duplicate
implementation of `PacketLink` or plain socket mechanics, and SHALL keep its zero-copy receive
`Area` and armed operations inside `longshore_sim`. Trace hashes and exploration state counts
SHALL match the pre-relocation baseline unless an intentional difference is recorded in
`comparison.md`.

#### Scenario: Trace hashes unchanged
- **WHEN** `sim_traces` and `sim_packet` run after relocating `PacketLink` and plain sockets to
  `ultrastate_sim`
- **THEN** every trace hash matches the pre-relocation baseline recorded in `comparison.md`

#### Scenario: PacketLink re-exported without duplication
- **WHEN** a test imports `PacketLink`, `End`, `PacketSizes`, `PacketFaults`, `PacketCounts`, or
  `PacketError` from `longshore_sim`
- **THEN** those types resolve to `ultrastate_sim`'s definitions and no `packet/link.rs`
  implementation exists in `longshore_sim`

#### Scenario: Zero-copy area and armed ops preserve draw order via hooks
- **WHEN** `sim_recv_zc`, `sim_send_zc`, `sim_armed_faults`, and `sim_packets` run
- **THEN** armed accepts, armed receives, zero-copy receives, and packet-boundary splitting succeed
  using `Sockets`'s two-phase hooks (`accept_into_range`, `recv_state`, `maybe_reset`,
  `packet_marks_ahead`, `take_rx`, and woken-peer reporting on `send`) with `Area` remaining solely
  inside `longshore_sim`

#### Scenario: One UltraState commit across simulator and explorer
- **WHEN** `cargo tree` runs in the workspace root and in `fuzz/`
- **THEN** `ultrastate_sim` and `ultrastate_sweep` resolve to the same commit
