## MODIFIED Requirements

### Requirement: Digests of explored machines
Every state machine explored SHALL provide a digest of everything in its
state that can change what it does next. The exploration SHALL audit
merges: when a state is reached a second time by a different list, both
lists SHALL be extended with the same answers for a stated number of
steps, and the run SHALL fail if their completions, events or digests ever
differ.

#### Scenario: Field left out of a digest
- **WHEN** a machine's digest leaves out a field that changes what it does next and the exploration reaches two states that differ only in that field
- **THEN** the merge audit fails and prints both lists

#### Scenario: Complete digest
- **WHEN** the pilot's exploration runs with the merge audit on
- **THEN** the audit finds no difference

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
- **WHEN** a crate in another repository names `longshore_explore`, `longshore_sim` and `longshore_common` as git dependencies on this repository
- **THEN** it builds and runs its explorations with them
