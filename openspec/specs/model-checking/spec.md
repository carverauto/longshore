# model-checking Specification

## Purpose
Exhaustive exploration of the real protocol code on the simulator with
stateright, within stated bounds on faults, reordering and steps; the
deliberate bugs each exploration must find; and `loom` histories judged
by a linearizability tester against a sequential spec.
## Requirements
### Requirement: Exhaustive exploration of the real code
The model checker SHALL explore a protocol state machine by running the
real code on the simulator with the scripted chooser. A state SHALL be the
list of answers given so far together with the digest of the simulator,
the digest of the machine under test, and the decision that comes next;
two states SHALL be the same when those digests and that decision are
the same, whatever list reached them. Each action SHALL answer the next
decision, and the next state SHALL be found by replaying the real code
from the start with the longer list. The scenario's own decisions (which
call to make next, when to advance time to the next deadline) SHALL be
asked of the same chooser.

#### Scenario: Every state within the bounds
- **WHEN** an exploration finishes without reaching its time limit
- **THEN** every distinct state reachable within its bounds was visited, and it reports the bounds, the number of states and the deepest list

#### Scenario: States merged
- **WHEN** two lists of answers reach the same digests and the same next decision
- **THEN** only one of them is explored further

#### Scenario: Time limit reached
- **WHEN** an exploration reaches its time limit before visiting every state
- **THEN** it fails and says that the space was not covered, unless the test is marked as sampling

### Requirement: Digests of explored machines
Every state machine explored SHALL provide a digest of everything in its
state that can change what it does next, compiled only with the `sim`
feature. The exploration SHALL audit merges: when a state is reached a
second time by a different list, both lists SHALL be extended with the
same answers for a stated number of steps, and the run SHALL fail if
their completions, events or digests ever differ.

#### Scenario: Field left out of a digest
- **WHEN** a machine's digest leaves out a field that changes what it does next and the exploration reaches two states that differ only in that field
- **THEN** the merge audit fails and prints both lists

#### Scenario: Complete digest
- **WHEN** the pilot's exploration runs with the merge audit on
- **THEN** the audit finds no difference

### Requirement: Properties over the real state
An exploration SHALL check its safety properties with `always` on every
state visited, SHALL check progress as `always` on every state where
nothing is left to decide, and SHALL check coverage with `sometimes`. A
`sometimes` property that no state satisfies SHALL fail the run. Progress
SHALL NOT rely on `eventually`.

#### Scenario: Safety broken
- **WHEN** a state is reached where an invariant does not hold
- **THEN** the run fails and prints the shortest list of answers that reaches it

#### Scenario: Stuck at the end
- **WHEN** a state with nothing left to decide has an operation still pending or a call without an answer
- **THEN** the run fails as a lack of progress

#### Scenario: Back where it was
- **WHEN** a run comes back to a state it has already passed through on its own path
- **THEN** the run fails as a lack of progress and prints the path round the cycle

#### Scenario: Not finished within the bound
- **WHEN** a run takes more than the scenario's stated number of steps
- **THEN** the run fails and says that the bound on steps was reached

#### Scenario: Case never reached
- **WHEN** no state satisfies a `sometimes` property, such as a reset during a response body
- **THEN** the run fails and names the property, so that a scenario that cannot reach its faults is noticed

### Requirement: Failures replay as tests
A failing exploration SHALL print the list of answers that reaches the
failure, and that list SHALL replay as an ordinary test with the scripted
chooser and no model checker, failing in the same way.

#### Scenario: Replay
- **WHEN** a printed list is pasted into the replay test of its scenario
- **THEN** the test fails at the same step with the same message

#### Scenario: Kept after the fix
- **WHEN** the bug is fixed
- **THEN** the replay test is kept and passes

### Requirement: HTTP connection pool explored
The plain HTTP/1.1 client SHALL be explored with a pool of two
connections and three requests against the simulator's test server,
under connect refusals, resets, short sends, partial receives and delays,
with at most two faults per run and a stated bound on departures from the
first order of a tick's completions. The exploration SHALL check:
every request ends exactly once, with a response or an error; a response
that ends well carries the head and body the server sent for that
request; a connection carries at most one request at a time; a
connection closed by a fault is not used again; and, where nothing is
left to decide, no operation is pending and every connection is idle or
closed.

#### Scenario: Pilot passes
- **WHEN** the HTTP pool exploration runs to completion within its bounds
- **THEN** every property holds and every `sometimes` property is reached

#### Scenario: Bounds reported
- **WHEN** an exploration finishes
- **THEN** its report states the fault budget, the bound on departures from the first order, the bound on steps and the sizes tried

#### Scenario: Faults covered
- **WHEN** the exploration finishes
- **THEN** a reset has been reached while a request is being sent, while a response head is being received and while a response body is being received, and a short send and a partial receive have each been reached in a head and in a body

#### Scenario: Known bug found
- **WHEN** the client is changed so that a connection reset during a response body leaves the connection marked idle
- **THEN** the exploration fails and prints a list that replays the failure

### Requirement: Run on every pull request
The explorations and the mailbox reference model SHALL run from one script,
`scripts/test-explore.sh`, on macOS and Linux, and in continuous
integration on every pull request within a stated time limit.

#### Scenario: Pull request
- **WHEN** a pull request is checked
- **THEN** every exploration runs to completion, and the run fails if one does not

#### Scenario: Fork patched
- **WHEN** a fix is pushed to the fork's `master` and taken with `cargo update -p stateright`
- **THEN** the explorations build and run against it with no other change

#### Scenario: Published without the model checker
- **WHEN** a crate whose tests use `stateright` is packaged for publishing
- **THEN** the packaged manifest names no `stateright` dependency and the package verifies

