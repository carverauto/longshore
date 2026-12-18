## MODIFIED Requirements

### Requirement: Exhaustive exploration of the real code
The model checker SHALL explore a protocol state machine by running the
real code on the simulator with the scripted chooser. A state SHALL be the
list of answers given so far together with the digest of the simulator,
the digest of the machine under test, and the decision that comes next;
two states SHALL be the same when those digests and that decision are
the same, whatever list reached them. Each action SHALL answer the next
decision. The explorer SHALL go on from a copy of the world: kept in an
arena, or, for a world that holds memory C code allocates, its list of
answers run again on a fresh world. The scenario's own decisions (which
call to make next, when to advance time to the next deadline) SHALL be
asked of the same chooser.

#### Scenario: Every state within the bounds
- **WHEN** an exploration finishes without reaching its time limit
- **THEN** every distinct state reachable within its bounds was visited, and it reports the bounds, the number of states and the depth

#### Scenario: States merged
- **WHEN** two lists of answers reach the same digests and the same next decision
- **THEN** only one of them is explored further

#### Scenario: Time limit reached
- **WHEN** an exploration reaches its time limit before visiting every state
- **THEN** it fails and says that the space was not covered

### Requirement: Digests of explored machines
Every state machine explored SHALL provide a digest of everything in its
state that can change what it does next. The exploration SHALL audit
merges: the first time a state is reached by a second list, the first
list SHALL be run again and reach the same digest. Worlds that can be
compared whole SHALL then be compared field by field. Worlds that cannot,
such as Longshore's, whose objects have no equality, SHALL be compared
by what they do: both lists SHALL be followed on with the same answers in
a stated number of runs, the first answering 0 and the others from
seeds, for a stated number of quiet points, and the run SHALL fail if
their digests or what they show ever differ.

#### Scenario: Field left out of a digest
- **WHEN** a machine's digest leaves out a field that changes what it does next and the exploration reaches two states that differ only in that field
- **THEN** the merge audit fails and prints both lists

#### Scenario: Complete digest
- **WHEN** the pilot's exploration runs with the merge audit on
- **THEN** the audit finds no difference

### Requirement: Run on every pull request
The explorations and the mailbox reference model SHALL run from one script,
`scripts/test-explore.sh`, on macOS and Linux, and in continuous
integration on every pull request within a stated time limit.

#### Scenario: Pull request
- **WHEN** a pull request is checked
- **THEN** every exploration runs to completion, and the run fails if one does not

#### Scenario: Explorer moved on
- **WHEN** UltraState's `main` moves on and is taken with `cargo update -p ultrastate_sweep`
- **THEN** the explorations build and run against it with no other change

#### Scenario: Published without the explorer
- **WHEN** a crate whose tests use `ultrastate_sweep` is packaged for publishing
- **THEN** the packaged manifest names no `ultrastate_sweep` dependency and the package verifies

## REMOVED Requirements

### Requirement: The explorer is a crate
**Reason**: Longshore's explorations run on UltraState's explorer,
`ultrastate_sweep`; `crates/longshore_explore` and the stateright fork go.
**Migration**: A program that explored with `longshore_explore` names
`ultrastate_sweep` as a git dependency on UltraState's branch `main`
(see "The explorer is UltraState's").

## ADDED Requirements

### Requirement: The explorer is UltraState's
Every exploration in the workspace SHALL run on UltraState's crate
`ultrastate_sweep`, named only under `[dev-dependencies]` as a git
dependency on UltraState's branch `main`, the same branch as
`ultrastate_sim`, so that both resolve to one commit. A test binary that
explores in the arena SHALL install the explorer's arena as its global
allocator. The loom histories SHALL be judged by its linearizability
tester. Moving to it SHALL leave every exploration covering the same
states, and every deliberate bug found.

#### Scenario: Explorations unchanged by the move
- **WHEN** the explorations run before and after the move
- **THEN** each covers the same number of states and generates the same number, and each deliberate bug is still found

#### Scenario: Published crates free of it
- **WHEN** a published crate is packaged
- **THEN** its manifest names no `ultrastate_sweep`

#### Scenario: One commit of UltraState
- **WHEN** the lock file is resolved
- **THEN** `ultrastate_sim` and `ultrastate_sweep` come from the same commit
