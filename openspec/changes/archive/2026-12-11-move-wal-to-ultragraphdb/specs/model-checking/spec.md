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

## MODIFIED Requirements
### Requirement: Coverage from a statechart
A machine declared with `statechart!` and checked by models SHALL report
its coverage from its graph, beside any cases its explorations list by
hand: after a coverage run, every state never entered and every
transition and branch never taken SHALL be named, with the signals each
leaf ignored, and the run SHALL write the machine's observed drawing
beside its declared one, as build output. A coverage run SHALL be a
process of its own that runs its models one after another, reading and
resetting the counts between them, since they are kept per machine type
in a process: a test target of its own, or a test of a harnessed binary,
not run with the others, that another test runs the binary again to run
alone. It SHALL fail when a row it names as a model's target is not
taken. A row counted as taken was executed; that its result was seen is
what each model's reachability properties show.

#### Scenario: An unreached branch named
- **WHEN** no model of a coverage run takes a branch
- **THEN** the run names the branch and the observed drawing marks its row

#### Scenario: A target missed
- **WHEN** a coverage run names a transition as a model's target and the model never takes it
- **THEN** the run fails, naming the model and the transition

## REMOVED Requirements
### Requirement: Log explored
**Reason**: `longshore_wal` moves to UltraGraphDB (carverauto/longshore#96), and its explorations move with it.
**Migration**: The requirement moves to UltraGraphDB's specs; it runs there with `longshore_explore`.
