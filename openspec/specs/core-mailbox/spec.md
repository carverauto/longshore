# core-mailbox Specification

## Purpose
Bounded lock-free queues that carry fixed-size `Copy` messages from any
thread into an I/O thread, wake that thread through its completion queue,
and return answers through preallocated slots. The S3 client is built on
them.
## Requirements
### Requirement: Mailbox into an I/O thread
The mailbox SHALL carry fixed-size messages from any thread to the one
thread that owns an `Io`, in a queue whose capacity is fixed when it is
built, and SHALL wake that thread through its backend.

#### Scenario: Message while the receiver waits
- **WHEN** the receiver is waiting in `tick` and another thread sends a message
- **THEN** the receiver's `AwaitWake` completes and it takes the message

#### Scenario: Order from one sender
- **WHEN** one sender sends two messages
- **THEN** the receiver takes them in the order sent

#### Scenario: No timer
- **WHEN** a message is sent and the receiver has no timer pending
- **THEN** the receiver takes the message

#### Scenario: Receiver without a backend
- **WHEN** the receiver waits for a message by parking and a sender sends one
- **THEN** the receiver takes the message

### Requirement: Back pressure
A send to a full mailbox SHALL be refused and return the message, and the
queue SHALL allocate nothing after it is built.

#### Scenario: Full
- **WHEN** as many messages are queued as the capacity allows and another is sent
- **THEN** the send is refused and the queued messages are unchanged

#### Scenario: No allocation
- **WHEN** messages are sent and taken under the allocator that aborts on allocation
- **THEN** the run completes

### Requirement: Answers
The mailbox crate SHALL provide slots through which the receiving thread
answers a caller, who waits either by blocking or by a future, for any
answer type, and SHALL let a caller wait for a slot on several mailboxes at
once.

#### Scenario: Blocking caller
- **WHEN** a caller sends a request and waits by blocking
- **THEN** it returns with the answer the receiver gave

#### Scenario: Future
- **WHEN** a caller awaits the same request as a future
- **THEN** its waker is called when the receiver answers and the future yields the answer

#### Scenario: Caller gives up
- **WHEN** a caller drops its wait before the answer
- **THEN** the slot is freed when the receiver answers, the number the caller attached is handed back to the receiver, and no other caller is given that answer

#### Scenario: More waiters than slots
- **WHEN** one slot is in use and two callers wait for it
- **THEN** both wait, and each is given the slot in turn

#### Scenario: Waiting within the preallocated number
- **WHEN** no more callers wait than the number set at build, under the allocator that aborts on allocation
- **THEN** the run completes

### Requirement: Stopping
A sender SHALL be able to ask the receiver to stop. Messages queued before
the request SHALL be delivered and messages sent after it SHALL be refused
as closed.

#### Scenario: Queued before the stop
- **WHEN** a message is queued and a stop is then asked for
- **THEN** the receiver takes the message and then the stop

#### Scenario: Sent after the stop
- **WHEN** a message is sent after a stop was asked for
- **THEN** the send is refused as closed

#### Scenario: Stop when full
- **WHEN** the queue is at its capacity and a stop is asked for
- **THEN** the stop is accepted

### Requirement: Closing
When the receiver closes, every message SHALL be either taken by the
receiver or refused to its sender, and every caller whose request was sent
and not answered SHALL be given the closed error.

#### Scenario: Send racing a close
- **WHEN** a sender sends while the receiver closes, in any interleaving
- **THEN** the message is taken by the receiver or the send is refused, and never neither

#### Scenario: Receiver answers first
- **WHEN** the receiver answers one of two waiting callers and then closes
- **THEN** the first caller gets its answer and the second the closed error

#### Scenario: Send after close
- **WHEN** a message is sent after the receiver has closed
- **THEN** the send is refused as closed

### Requirement: Checked under the model
The queue, the slots, stopping and closing SHALL be checked by model tests
that explore the interleavings of their threads.

#### Scenario: Queue under the model
- **WHEN** two senders and the receiver run under the model
- **THEN** every message is taken exactly once in every interleaving explored

### Requirement: Replay in the simulator
Mailboxes between several simulated backends on one thread SHALL deliver
messages in an order fixed by the backends' seeds and the test's order of
ticks.

#### Scenario: Two cores in one simulation
- **WHEN** two simulated backends exchange messages and the run is repeated with the same seeds and order of ticks
- **THEN** both runs deliver the same messages in the same order

### Requirement: S3 client on the mailbox
The S3 client SHALL use the mailbox for its hand-off with no change to the
behaviour of its calls.

#### Scenario: Client tests
- **WHEN** the client's tests and its model tests run after the move, unedited
- **THEN** they pass

#### Scenario: Failed thread
- **WHEN** an I/O thread's backend fails while callers hold lent buffers
- **THEN** each caller is answered and the buffers' memory stays valid until the client is dropped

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

