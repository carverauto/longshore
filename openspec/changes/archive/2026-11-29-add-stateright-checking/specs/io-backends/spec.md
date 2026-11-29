## ADDED Requirements
### Requirement: Simulator decisions made by a chooser
The simulator SHALL ask every random decision it makes of a chooser given
when it is built: whether a fault fires, how many bytes a partial transfer
moves, which bit is flipped, how long a delay lasts, and the order of a
tick's completions. A seeded chooser SHALL draw exactly as
the simulator's pseudo-random numbers do before this change. A scripted
chooser SHALL take its answers in order from a list, SHALL record how many
answers each decision had, and SHALL NOT ask a decision whose fault rate
is zero.

#### Scenario: Existing seeds
- **WHEN** a simulation that ran before this change is run again with the seeded chooser, the same seed and the same inputs
- **THEN** its trace hash is the same

#### Scenario: Same script, same run
- **WHEN** a simulation is run twice with the scripted chooser and one list of answers
- **THEN** both runs deliver the same completions in the same order and end with the same digest

#### Scenario: Fault turned off
- **WHEN** the scripted chooser drives a simulation whose reset rate is zero
- **THEN** no decision about a reset is recorded and no connection is reset

#### Scenario: List runs out
- **WHEN** the simulator asks a decision with more than one answer after the scripted list has been used up
- **THEN** the run stops at that decision and reports how many answers it had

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

#### Scenario: Production build
- **WHEN** a crate is built without the `sim` feature
- **THEN** neither the chooser nor the digest is compiled in
