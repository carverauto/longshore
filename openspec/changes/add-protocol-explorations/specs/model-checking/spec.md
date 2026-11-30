## ADDED Requirements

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
