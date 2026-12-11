## ADDED Requirements
### Requirement: The explorer is a crate
The explorer SHALL be the crate `longshore_explore`, `publish = false`,
which every exploration in the workspace names as a development
dependency instead of including the explorer's source by path, and which
a program outside the workspace can name as a git dependency on this
repository. A test binary that explores SHALL install the explorer's arena
as its global allocator. No published crate SHALL name it except under
`[dev-dependencies]` by path. The explorer's move to a crate SHALL leave
every exploration visiting the same states.

#### Scenario: Explorations unchanged by the move
- **WHEN** the explorations of every crate that used the explorer run before and after it becomes a crate, on macOS and in the Linux container
- **THEN** each visits the same number of states, and each deliberate bug is still found

#### Scenario: Published crates free of it
- **WHEN** a published crate is packaged
- **THEN** its manifest names no `longshore_explore`, and the stateright git dependency stays out of it

#### Scenario: Used from another repository
- **WHEN** a crate in another repository names `longshore_explore` and `longshore_common` as git dependencies on this repository
- **THEN** it builds and runs its explorations with them

## REMOVED Requirements
### Requirement: Log explored
**Reason**: `longshore_wal` moves to UltraGraphDB (carverauto/longshore#96), and its explorations move with it.
**Migration**: The requirement moves to UltraGraphDB's specs; it runs there with `longshore_explore`.

### Requirement: Coverage from a statechart
**Reason**: Its only subject was `longshore_wal`'s log machine; no longshore crate declares a `statechart!` after the move.
**Migration**: The requirement moves to UltraGraphDB's specs with the WAL.
