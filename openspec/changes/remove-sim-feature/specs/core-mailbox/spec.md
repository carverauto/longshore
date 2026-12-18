## MODIFIED Requirements

### Requirement: Reference model of the hand-off
The mailbox SHALL have a reference model of its behaviour (the bounded
queue, slots, waiters, `stop`, `close`, `detach`, and callers that
abandon a call), checked by `ultrastate_sweep`'s checker for every order
of operations within stated bounds of at least three callers, two slots
and a queue of two. It SHALL check that every
message accepted is taken exactly once and every message refused is never
taken, that at most one `Stop` is delivered and nothing after it, that a
slot is never held by two callers and never lost, that a detached tag is
returned at most once and its slot freed with it, and that every caller, once nothing is
left to do, has an answer or the closed error.

#### Scenario: Within the bounds
- **WHEN** the reference model is checked with three callers, two slots and a queue of two
- **THEN** every reachable state is visited and every property holds

#### Scenario: Bound stated
- **WHEN** the check finishes
- **THEN** it reports the bounds it ran with and the number of distinct states it visited

#### Scenario: Broken rule found
- **WHEN** the model is changed so that the receiver returns a detached caller's tag without freeing its slot
- **THEN** the check fails and prints the shortest order of operations that breaks the rule

### Requirement: Model tests judged against the reference
Each `loom` model test SHALL record every call it makes and every result
it observes, for the mailbox and for the S3 client's hand-off, and SHALL
fail if `ultrastate_sweep`'s linearizability tester finds no order of
those calls, run one at a time on the reference model, that gives the observed results.

#### Scenario: Result the reference allows
- **WHEN** a model test observes a send refused as closed in an interleaving where the close came first
- **THEN** the history is accepted

#### Scenario: Result the reference forbids
- **WHEN** a model test observes a message taken that its sender was told was refused
- **THEN** the test fails and prints the history and the interleaving that produced it

#### Scenario: Recording adds no interleavings
- **WHEN** a model test runs with its history recorded
- **THEN** `loom` explores the same number of interleavings as without recording
