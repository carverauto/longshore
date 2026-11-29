## ADDED Requirements
### Requirement: Reference model of the hand-off
The mailbox SHALL have a stateright reference model of its behaviour (the
bounded queue, slots, waiters, `stop`, `close`, `detach`, and callers that
abandon a call), checked for every order of operations within stated
bounds of at least three callers, two slots and a queue of two. It SHALL check that every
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

### Requirement: Real mailbox explored on one thread
The real mailbox SHALL be explored on one thread through every order of
its calls within the reference model's bounds: callers' `call`,
`try_send`, `stop`, polling and dropping a call's future, and the
receiver's `try_recv`, `answer`, `begin_close`, `finish_close` and
`stop`, each call taken whole as one step. After every step its results
SHALL be those the reference model gives for the same calls in the same
order, and the exploration SHALL keep the properties of the reference
model. This checks the order of calls; the memory orderings of the
atomics remain the `loom` tests' to check.

#### Scenario: Calls nobody combined by hand
- **WHEN** the exploration runs with three callers, two slots and a queue of two
- **THEN** every order of calls within those bounds is run against the real mailbox and every result matches the reference

#### Scenario: Result differs from the reference
- **WHEN** the real mailbox gives a result the reference model does not give for the same calls
- **THEN** the exploration fails and prints the calls in order, and they replay as an ordinary test

### Requirement: Model tests judged against the reference
Each `loom` model test SHALL record every call it makes and every result
it observes, for the mailbox and for the S3 client's hand-off, and SHALL
fail if stateright's linearizability tester finds no order of those calls,
run one at a time on the reference model, that gives the observed results.

#### Scenario: Result the reference allows
- **WHEN** a model test observes a send refused as closed in an interleaving where the close came first
- **THEN** the history is accepted

#### Scenario: Result the reference forbids
- **WHEN** a model test observes a message taken that its sender was told was refused
- **THEN** the test fails and prints the history and the interleaving that produced it

#### Scenario: Recording adds no interleavings
- **WHEN** a model test runs with its history recorded
- **THEN** `loom` explores the same number of interleavings as without recording
