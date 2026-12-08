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

### Requirement: File set explored
The model checker SHALL explore `longshore_file`'s `Files` on the
simulated disk by answering every random decision of the file model
(the next operation, its file and span, and where a reported fault, a
failed sync, a placed fault or a power loss falls) through the scripted
chooser, within stated bounds on operations, files, faults and power
losses. Silent faults are not explored; they stay with the seeded
`Silent` campaign. The file
model's invariants F1 to F10 SHALL be the properties, checked after
every step, and the seeded runs of the file model SHALL draw exactly as
before, so existing seeds give the same runs.

#### Scenario: Every bounded run keeps the file contract
- **WHEN** the exploration runs within its bounds
- **THEN** every state it reaches keeps invariants F1 to F10, and every
  operation accepted is reported exactly once

#### Scenario: Power loss at every point
- **WHEN** a power loss is allowed within the bounds
- **THEN** it is tried after every operation the bounds allow, and what
  each file holds after recovery is what the model says survives

#### Scenario: Existing seeds unchanged
- **WHEN** the file model runs a seed with the seeded chooser
- **THEN** it performs the same operations and faults as before this
  change

### Requirement: Connections explored
The model checker SHALL explore `longshore_tcp`'s `Net` by answering
the steps its explorations' palettes draw (turns of the backend, in
which time passes, sends, pulls of events and frames, releases of held
frames, closes and shutdowns, on the connections set up at the start)
and every simulator fault through the scripted chooser, within stated
bounds per fault campaign. Lent sends and cancels are not explored; they
stay with the seeded TCP model.
The model's checks of what each side received, in order and whole,
SHALL be the properties. The seeded model SHALL draw exactly as before,
and the failures saved under `tests/tcp/model/found/` SHALL still
replay.

#### Scenario: Plain connections within bounds
- **WHEN** the exploration of plain connections runs within its bounds
- **THEN** every frame sent is received whole and in order or the
  connection ends with an error both sides see, and no state breaks a
  property

#### Scenario: Saved failures still replay
- **WHEN** the model test replays a failure saved under `found/`
- **THEN** it takes the same steps as before this change

### Requirement: S3 store explored
The model checker SHALL explore `longshore_s3`'s `S3` store against the
in-tree HTTP server on one simulated `Io`, answering through the
scripted chooser the server's scripted behaviour per request (success,
slow down, server error, a wrong checksum, a refusal), the network
faults and the order of completions, within stated bounds on operations
in flight, faults and retries. The properties SHALL be that every
operation ends exactly once; that an object is reported stored only if
the server stored it; that a response with a wrong checksum is never
accepted; that no request is retried past its limit; and that a caller's
request is never signed with a credential that has not been validated.

#### Scenario: Retries and backoff within bounds
- **WHEN** the server answers slow down or a server error within the
  bounds
- **THEN** each operation is retried no more than its limit, after its
  backoff, and ends exactly once with the outcome the server's last
  answer gives

#### Scenario: Credential rotation
- **WHEN** new credentials are offered while operations are in flight
- **THEN** no caller's request is signed with them before their
  validation succeeds, and a failed validation leaves the old ones in use

### Requirement: TLS streams explored
The model checker SHALL explore a TLS `Stream` pair on the simulator,
with the simulator's seeded crypto provider, under short sends, partial
receives, delays, resets and flipped bits, within stated bounds. The
properties SHALL be that no plaintext a peer did not send is ever
delivered; that a flipped bit in a record ends the stream with an error
on the side that reads it; and that a close is seen by the peer after
every byte sent before it. `Net`'s TLS-secured connections SHALL be
explored by `Net`'s delivery exploration, with seeded handshakes and its
own faults and properties; flipped bits on them stay with the seeded TCP
model's flip campaign.

#### Scenario: A flipped bit never reaches the reader
- **WHEN** a bit of a record is flipped in transit
- **THEN** the reading side ends the stream with an error and delivers
  no plaintext from that record

#### Scenario: Close after every byte
- **WHEN** one side closes after sending
- **THEN** the other side receives every byte sent before the close,
  then sees the close

### Requirement: Mutants for the new explorations
Each exploration added by this requirement set SHALL have one deliberate
bug, compiled only under `--cfg longshore_mutant`, that changes the
explored code's behaviour, and `scripts/test-explore.sh --mutants` SHALL
require its exploration to find it.

#### Scenario: Each mutant found
- **WHEN** `scripts/test-explore.sh --mutants` builds each new mutant
- **THEN** its exploration reports a broken property, and the run fails
  if it does not

### Requirement: Diagnostics omitted from explored builds
Explorations SHALL be built under `--cfg longshore_explore`, under which
state kept only for diagnostics (counters read only by getters, the
simulator's trace hash and packet log, `Net`'s coverage tables, and the
models' statistics and traces) SHALL be zero-sized or absent, so that no
replay builds or updates it. State that any behaviour reads SHALL NOT be
treated as a diagnostic. Builds without the cfg SHALL keep every
diagnostic as before.

#### Scenario: Same states without diagnostics
- **WHEN** an exploration runs under `longshore_explore`
- **THEN** it covers the same number of states as the same exploration
  counted with the diagnostics present, and the digests read no
  diagnostic field

#### Scenario: Real-world builds unchanged
- **WHEN** any crate is built and tested without `longshore_explore`
- **THEN** its diagnostics and the seeded tests' trace hashes are as
  before

### Requirement: Cache explored
The model checker SHALL explore `longshore_s3_cache`'s `Cache` on one simulated `Io` with its disk tier, a simulated origin and clients, answering through the scripted chooser the origin's behaviour for each request (success, a stall, a server error, a short body, a wrong range, a changed ETag, a refusal), the network and disk faults, kills and restarts, and the order of completions, within stated bounds on clients, keys, blocks, chunks of each tier, fills in flight and faults. The explorations SHALL be: the tiers and index alone (fill, hit, demote, promote, evict, restart from the log, a planned stop that saves the memory tier and the start that restores it); fills (claims, the race, the cap, a changed object); serving under each consistency mode with writes through and around the cache; and a cluster of two nodes with a membership change and a relayed request. The properties SHALL be that every request ends exactly once; that every byte served is of one version of the named object that the origin held and the mode allows; that a block is fetched at most twice at a time; that no chunk is free while held, owned twice, or leaked; that the index names a chunk only if it holds that block; that replay of the log names no chunk whose block was not wholly written; and that a request refused for its signature or its prefix receives nothing of the object. Each exploration SHALL provide a digest of its state and SHALL have a deliberate bug under `--cfg longshore_mutant` that `scripts/test-explore.sh --mutants` requires it to find.

#### Scenario: A changed object during a multi-block read
- **WHEN** the origin's object changes between the fills of two blocks of one response, in any order of completions within the bounds
- **THEN** no response carries bytes of both versions, and every request ends exactly once

#### Scenario: Eviction against a send in flight
- **WHEN** a block is evicted, its chunk refilled for another block and a send of the first is still in flight, in any order within the bounds
- **THEN** the send carries the first block's bytes or the request fails, and never the second block's

#### Scenario: A kill at any point of a demotion
- **WHEN** the process is killed at each point of a batch of disk writes and their log records
- **THEN** the cache rebuilt on the same files serves only bytes of the right blocks

#### Scenario: A kill at any point of a planned stop
- **WHEN** the process is killed at each point of a stop that saves the memory tier, and at each point of the start that follows, the retraction of the mark included
- **THEN** the cache rebuilt on the same files serves only bytes of the right blocks, whether or not the machine was rebooted in between

#### Scenario: Power lost at any point of a planned stop and after it
- **WHEN** the machine loses power at each point of a stop, of the start that follows it in the same boot or the next, and of that start's writes to chunks the stop wrote, with all, none or a part of each write that was not synced left on the drive
- **THEN** every block the start after it names is there with its own bytes, and what a stop that ended left on disk the start that follows it undisturbed has

#### Scenario: A kill at any point of a rewrite of the log
- **WHEN** the store's log is rewritten several times in a run and the process is killed at each point before, in and after each rewrite
- **THEN** the store rebuilt on the same files names only blocks that are there, each with its own bytes, and the exploration reaches a kill in the middle of a rewrite and a start that takes blocks back from a log that was rewritten

#### Scenario: Through mode, write against read
- **WHEN** a write through the cache and reads of the same key are interleaved in every order within the bounds
- **THEN** no read that starts after the write was answered returns the object as it was before

#### Scenario: A membership change against a relay
- **WHEN** two nodes hold different memberships while a request is relayed
- **THEN** the read is answered correctly under its mode or with 503, never from a version the mode excludes

#### Scenario: A kill between two operations started together
- **WHEN** a block's write and an append to the log are in flight together and the process is killed
- **THEN** the exploration reaches the kill with either one done and the other not, the backend holding an operation back being one of the faults it places, since a tick of the simulator otherwise completes all that is in flight

#### Scenario: Each deliberate bug is found
- **WHEN** `scripts/test-explore.sh --mutants` builds the mutant of each cache exploration (a write to disk believed after its block was dropped, a fill without `If-Match`, a block said to the log before its write has ended, the mark of a planned stop left to stand while chunks are written again, a path not forgotten before a write is answered)
- **THEN** that exploration reports a broken property, and the run fails if it does not

#### Scenario: A failure replays
- **WHEN** an exploration of the cache fails
- **THEN** it prints the list of answers, which replays as an ordinary test

### Requirement: Log explored
The model checker SHALL explore `longshore_wal`'s `Logs` on the simulated
disk with logs in one pool, two in one table block and one in another, answering every decision of the log model
through the scripted chooser: the next operation and its log (append,
truncate, trim, reset, record write, read, remove and add, repair, close
and reopen), the order in which entry writes, table writes and syncs
complete, and where a failed sync, a torn write, a corrupt bit, a power
loss or a process exit falls, within stated bounds on entries, chunks,
operations, faults and power losses. The invariants W1 to W12 SHALL be
the properties, checked after every step and every reopening. A
deliberate bug for each of these SHALL be found: `flushed` raised past an
entry not durable; a table entry written with a `flushed` no completed
barrier made durable; a sync submitted before its barrier's table writes
completed; a barrier raising `flushed` of a log truncated under it; a
restart reading beyond the target; the entries between `flushed` and the
target taken without arriving at the target's checksum; a log with ops
missing opened without being held; a held log's table entry changed by a
barrier in anything but its mark; a repair of an open log written before
its mark is durable; an opening that reports before it has written again and synced;
a truncation that takes effect with a write of the log in flight;
appends taken again before a truncation's barrier completed; a dropped
chunk taken before its barrier completed; a table block or a record copy
chosen by the lower number; a record of another log's taken for a log's
own; a hold lost when a barrier writes its block; a held log repairing
into, or freeing, a chunk another log owns; a removal that does not wait
for a record write; the header written before the table is durable; an append into a chunk another log owns; and a log's target raised
past a write of it still in flight.

#### Scenario: Every bounded run keeps the log's contract
- **WHEN** the exploration runs within its bounds
- **THEN** every state it reaches keeps invariants W1 to W12, and every operation accepted is reported exactly once

#### Scenario: Power loss at every point
- **WHEN** a power loss is allowed within the bounds
- **THEN** it is tried after every step, and each reopening finds every op reported flushed in the prefix, or holds its log and reports the op missing or unjudged, or holds it for its table block, or reports its slot unreadable

#### Scenario: Deliberate bugs found
- **WHEN** the exploration runs with `--cfg longshore_mutant` for each of the log's deliberate bugs
- **THEN** each is found, and its failing list of answers replays as an ordinary test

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
what each model's reachability properties show. `longshore_wal`'s log
machine SHALL be the first so reported.

#### Scenario: An unreached branch named
- **WHEN** no model of a coverage run takes a branch
- **THEN** the run names the branch and the observed drawing marks its row

#### Scenario: A target missed
- **WHEN** a coverage run names a transition as a model's target and the model never takes it
- **THEN** the run fails, naming the model and the transition

