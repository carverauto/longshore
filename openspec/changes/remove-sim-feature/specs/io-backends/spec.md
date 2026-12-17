## ADDED Requirements

### Requirement: The simulator is a crate
The simulator SHALL be the crate `longshore_sim`, `publish = false`. A
published crate SHALL name it only under `[dev-dependencies]` by path, and
no Cargo feature SHALL bring the simulator into a crate. Its `SimIo` SHALL
hand on every method of `Io` to the engine, those with a default body
included, and a lint SHALL check that. A program outside the workspace can
name the crate as a git dependency on this repository, together with
Longshore's other crates from there.

#### Scenario: Published crates free of it
- **WHEN** a published crate is packaged
- **THEN** its manifest names neither `longshore_sim` nor `ultrastate_sim`, and the package verifies

#### Scenario: A method not handed on
- **WHEN** `SimIo` leaves out a method of `Io` that has a default body
- **THEN** clippy fails and names the method

#### Scenario: Used from another repository
- **WHEN** a crate in another repository names `longshore_sim` and `longshore_common` as git dependencies on this repository
- **THEN** it builds and runs its tests on the simulator

## MODIFIED Requirements

### Requirement: Digest of the simulator's state
The simulator SHALL compute, on request, a 128-bit digest of everything in
its state that can change what it does next: sockets and their states,
bytes in flight and buffered, pending operations and their tokens, file
contents and durability, timers, virtual time, and the chooser's remaining
fault budget. The digest SHALL NOT include the trace hash or anything else
that records how the state was reached.

#### Scenario: Same state by two paths
- **WHEN** two runs reach the same sockets, bytes, operations and time by different orders of completions
- **THEN** their digests are equal

#### Scenario: One byte different
- **WHEN** two runs differ only in one byte waiting to be received on one socket
- **THEN** their digests differ
