## Context
Two kinds of testing check the state machines today, and neither can say
that everything within a bound was tried.

- The `loom` tests (`scripts/test-model.sh`) take scenarios written by
  hand: two threads, queues of one or two, a preemption bound of one or
  two. `loom` runs every interleaving of each scenario, but only the
  scenarios someone wrote.
- The simulator draws every fault and every order from `Prng` (a seed).
  A thousand seeds find common failures; a fault that has to land on one
  completion out of hundreds is found by luck.

Stateright explores a `Model` exhaustively: `init_states`, `actions`,
`next_state`, and `always` / `sometimes` / `eventually` properties, with
BFS or DFS (0.31.0; `State: Hash + Clone + PartialEq + Send + Sync`). It
does not run real threads or model atomics. How it behaves was checked
against its source and with tests before this design was settled (see
"Verified behaviour" below). Several parts of the design work around what
that check found. This design uses it to drive the real code,
through the simulator's random decisions, which are where the
nondeterminism of a single-threaded state machine comes from.

All of the simulator's draws are `Prng::chance(per_million)` (does a
fault fire) or `Prng::below(n)` (one of `n`). The `Virtual` world owns
one `Prng` (`sim/simio.rs`), lends it to the disk (`&mut Prng` in
`disk.rs`, `disk_faults.rs`, `disk_log_read.rs`, `disk_types.rs`), and
the packet link owns another (`sim/packet/link.rs`).

## Goals / Non-Goals
- Goals:
  - Every distinct state of a protocol machine within stated bounds is
    reached, on the real code, and the bounds are printed with the result.
  - Properties are checked against the real state, and a failure replays
    as an ordinary test.
  - The mailbox gets a reference model; the real mailbox is checked
    against it for every order of calls; the `loom` tests are judged
    against it.
  - Existing seeds keep their trace hashes; production builds do not change.
- Non-Goals:
  - Replacing `loom`. Memory orderings stay its job.
  - TLS in the pilot. The rustls handshake allocates and holds state the
    digest cannot reach.
  - The allocation guard under exploration. Stateright allocates in the
    same process; the existing tests keep checking allocation.
  - Exploring every machine in this change. After the pilot, each further
    machine (multipart, file chains, TCP set, DNS) is a change of its own.

## Verified behaviour
Checked on 2026-11-29 against the stateright 0.31.0 source and with
throwaway tests (stateright 0.31.0, loom 0.7.3, release builds).

| Assumption | Result |
|---|---|
| `assert_properties` fails a `sometimes` with no example | Holds (`checker.rs:479-509`). |
| `assert_properties` fails a run that did not finish | **Does not hold.** It asserts `is_done()`, and `is_done()` is `job_broker.is_closed() \|\| every property has a discovery` (`bfs.rs:404`). After `timeout` or `target_state_count` stops a run, `is_done()` is `true` (four threads, 200 ms: stopped with `is_done() == true`). **Fixed in the fork.** |
| `timeout` stops a run | **Only with more than one thread.** It closes the job market, and a worker reads the market only when its own queue is empty (`job_market.rs`, `bfs.rs`). With one thread and a growing frontier, a 200 ms timeout was still running after 30 s. **Fixed in the fork.** |
| States are merged by `Hash` and `PartialEq` | **Only `Hash`.** The visited set holds a 64-bit fingerprint (ahash with fixed keys) of each state's `Hash` (`lib.rs:343-351`, `bfs.rs:326`). States that are not `PartialEq` but hash alike were merged (3 states, not 7). |
| `within_boundary` can mark a cut-off state | **Does not hold.** A state outside the boundary is dropped before it is counted or checked (`bfs.rs:312`). A boundary of 10 hid a counter that broke its invariant at 100. |
| `symmetry_fn` reduces a BFS search | **Does not hold.** Only DFS uses it (`dfs.rs:62`): 15 states under BFS, 9 under DFS. |
| BFS reports the shortest counterexample | **Only with one thread.** One worker pops FIFO; several share work in batches. |
| Paths are rebuilt by calling `next_state` again | Holds (`Path::from_action_indices`), so the model must be deterministic, which replay already requires. |
| `LinearizabilityTester` and `SequentialSpec` exist as assumed | Hold (`semantics/linearizability.rs`, `semantics.rs:73`). The tester also allows only one call in flight per thread. A second `on_invoke` is an error. |
| A blocking call can be judged | Holds. The reference answers `WouldBlock` when the call is made too early, and the tester places it after the call that unblocks it. A wait that returned before its answer began was rejected. |
| `loom` runs one thread at a time and does not see std primitives | Holds. Every `loom` thread ran on the model's OS thread, and a std-only critical section was never entered twice at once. |
| Recording adds no interleavings | Holds: 23 interleavings with and without recording (torn pair), and 6 and 6 for the correct pair. |
| The tester catches a real race under `loom` | Holds. A pair written as two stores was found inconsistent in 10 of 23 interleavings. A pair written as one store passed all 6. |

Both defects come from one cause, and so does a third found while
fixing them: stopping on a `finish_when` that matched before every
property had a discovery also left `is_done()` true. All three are fixed
in the fork, `marvin-hansen/stateright`, commit `b6b1686`.
- The job market now records an early stop, and `is_done()` reads it.
- Workers check whether the market is open between blocks.
- Twelve regression tests were added to the BFS and DFS test modules. Ten
  of them fail or hang on 0.31.0, and all pass on the fork, as does the
  rest of its suite.

longshore follows the fork's `master` branch; `51e6125` is the fix plus
its CHANGES entry. The scratch checks above were run again against that
revision:
a one-thread timeout stops and fails `assert_properties` as incomplete,
and a run stopped by its timeout or state count reports `is_done()`
false.

A fourth defect turned up while building the explorer (group 3): BFS
recorded every state that broke a property, or reached a `sometimes`
one, as that property's discovery, so a later, deeper state replaced the
first. A single-threaded BFS is documented to find the shortest path to
each discovery, and did not: a counter that breaks "below 4" at 4 was
reported by `[1, 2, 2]`, not `[2, 2]`. The fork keeps the first discovery
(`e13b7d8`, with a regression test that fails on 0.31.0). Three of the
fork's own tests had asserted the paths the overwriting happened to keep;
they now expect the first ones found, each as short or shorter and each a
valid example. longshore took the fix with `cargo update -p stateright`,
moving only `Cargo.lock`.

## Decisions

### Decision: One chooser for every draw, as an enum
`sim::choose::Chooser` replaces `Prng` wherever the simulator draws:

```rust
pub enum Chooser {
    Seeded(Prng),
    Scripted(Script),
}
impl Chooser {
    pub fn chance(&mut self, fault: Fault, per_million: u32) -> bool;
    pub fn below(&mut self, kind: Kind, n: u64) -> u64;
}
```

`Seeded` calls `Prng` exactly as today, with the same arguments in the
same order, so every existing seed gives the same trace hash. `Fault`
and `Kind` are ignored there.

`Scripted` holds a list of answers (`u16`), preallocated, and a fault
budget. A `chance` whose rate is zero, or whose fault has no budget left,
answers `false` without being asked. Every other draw is a decision:

| Draw | `Kind` | Answers |
|---|---|---|
| `chance` (a fault fires) | `Fault` named | `false`, `true` (spends the budget; `Script::free` exempts a fault) |
| one of several cases: order of a tick's completions, a misdirected write's target, what power loss keeps | `Pick` | every index `0..n` |
| a size, a length of time, a position: bytes of a short send or partial receive, a delay, a cut, a bit or byte to flip | `Size` | `0`, `n - 1`, `n / 2` (one or two when `n < 3`) |
| a draw read only as zero or not (`below(8) == 0`) | `Odds` | `0`, `1` |

Sizes take boundary answers rather than all `n`: a partial receive of a
2 KiB head would otherwise be 2048 branches. "Every state within the
bounds" means within this abstraction, and the exploration prints it.

When the list runs out at a decision with more than one answer, the
chooser records that decision (`Kind`, number of answers) as *next*,
answers `0` to everything after it, and marks the run *overrun*.
Nothing that happens after an overrun is used.

An enum, not a trait object or a generic: the disk functions take
`&mut Prng` today and take `&mut Chooser` after; no type parameter spreads
through `Engine<W>`, and there is no dynamic dispatch in seeded runs.

Alternatives: a generic `R: Choose` on `Virtual` (spreads into every
signature and test), or `&mut dyn Choose` (adds an indirect call to every
draw for no gain).

### Decision: States are taken only between steps
A digest taken in the middle of a call would miss what is on the stack,
so two different runs could look the same. States are therefore taken
only at *quiet points*, between the steps of a scenario's driver. A step
is one thing the driver does: make a call, run `tick` and hand each
completion to its owner, or move time to the next deadline. Several
decisions can be asked inside one step.

The stateright state is:

```rust
struct State {
    path: Vec<u16>,     // every answer from the start; not compared
    quiet: Digest,      // digest at the last quiet point reached
    since: Vec<u16>,    // answers given after that quiet point; compared
    next: Option<Decision>, // what is asked next; None when the run ended
    seen: Seen,         // invariants broken and cases reached at `quiet`
    steps: u32,         // steps taken; not compared
}
```

Stateright merges states by a 64-bit fingerprint of `Hash` alone, so
`Hash` is what decides a merge. It covers `quiet`, `since`, `next` and
`seen`. It leaves out `path`, and it leaves out `steps`, so a state
reached by paths of different lengths is explored once. `PartialEq`
compares the same fields, for consistency. A state in the middle of a
step is fixed by the quiet point before it plus the answers given since,
because the code is deterministic. Merging happens at quiet points, where
`since` is empty.

Leaving `steps` out of the hash would hide a cycle: a run that comes back
to an earlier state would merge with it and simply end. A replay sees
every quiet digest on its own path, so it checks the new one against
them. A repeat sets the `cycle` bit in `seen`, which changes the hash, so
the state is checked rather than merged, and it breaks the progress
property. In these scenarios virtual time only moves forward and every
call is consumed, so returning to an earlier state is a livelock.

- `init_states`: replay with an empty list.
- `actions`: `0..next.answers`; nothing when `next` is `None` or when
  `steps` has reached `steps_max` (the state is marked `cut`).
- `next_state`: replay `path + [a]` from a fresh world (build, then step
  until the chooser overruns or the scenario ends) and return the new
  state.

Each replay starts from nothing, so `next_state` costs time proportional
to the depth. Nothing needs to be `Clone` except the list. Replays are
independent, so the checker's `threads(n)` uses every core.

Alternatives: cloning the real world (`Engine`, pools, slot tables, the
client) for every state costs as much as replaying a short run, needs
`Clone` on every type, and puts a second copy of registered buffers in
every state. A state per decision with a digest taken mid-call is
unsound, as above.

### Decision: Digests are hand-written, then audited
`sim::digest` provides `Digester` (128 bits: one lane is the trace's
fold, the other the same fold with every part passed through the
splitmix64 finalizer first, from a different start) and

```rust
pub trait Digest { fn digest(&self, d: &mut Digester); }
```

compiled under `cfg(any(test, feature = "sim"))`. These implement it:
- the simulator: `Engine` (pending operations by token and kind, ready
  completions in order, the file table, `step_seq`, the wake flag) and
  `Virtual` (socket states and addresses, bytes in flight and buffered,
  the disk's durable and unsynced contents, timers, virtual time, and the
  chooser's remaining budget);
- the HTTP client (`Client`, `Conn`, `Stream`: each connection's state,
  the valid bytes of its buffers, deadlines, the counters the client
  reads back) and the in-tree `Server` with its scripted behaviour;
- the mailbox (queue indices and the messages between them, the pool's
  free slots and waiters, each cell's state and tag, the stop and close
  flags), behind a new `sim` feature on `longshore_mailbox`.

A digest takes what can change behaviour and leaves out pure statistics
nothing reads, the trace hash, and bytes outside a buffer's valid range.

The simulator's digest, as built (`sim::digest`, `sim/simio/digest.rs`):
- `Digester` is a `Hasher`, so most of the simulator's types derive
  `Hash`. These were also given it: `Op`, `Token`, `BufId`, `Sock`,
  `FileSlot`, `FileId`, `OpenFlags`, `Shut`, `KeepAlive`, `Completion`
  (all small `Copy` types). Like every `Hash` this change adds, in
  `longshore_common` and in the client, server, stream and mailbox, it is
  derived only with the `sim` feature (or in a crate's own tests), so a
  production build gains no `Hash` impl and no public API.
- `Engine`, `Virtual` and `SimSock` are written out by hand. They
  destructure their struct without `..`, so a new field does not compile
  until it is placed in the digest or named as left out. That is task
  2.4's check, made at compile time.
- Left out: the trace hash, the pool's address, the disk's fault counters
  and the ring-full count (nothing reads them back), a script's place in
  its list, the bytes of a socket's receive queue that were already taken,
  and the part of the ring buffers' free stack above its top.
- The whole registered buffer pool is digested. Its bytes belong to the
  callers, and a send reads them when it runs, so any of them may matter.
  Stale bytes in a buffer can keep two states apart that would behave
  alike; that costs merges, not soundness, and is measured in task 4.6
  before anything narrower is tried.
- Two orders of completions do not always reach the same state. Two
  echoes delivered in different orders ended 0.2 ms of virtual time
  apart, with different operations pending, and their digests rightly
  differ. Two sends on two connections, completed in one tick and
  delivered in either order, do reach one state: the digests are equal,
  and the trace hashes differ.

**Incidental state is left out (measured on the pilot, task 4.6).** The
stateright author's advice is to keep out of a model what only records
history or serves diagnostics, and to bound the space. A first exploration
of the pool, with no faults, visited 29,256 states, and 199 random orders
ended in 168 distinct digests. What kept them apart, and what is now taken
out, each by a rule that the merge audit checks:
- **Operation and chain ids.** These are a counter in submission order:
  57 distinct id lists against 6 distinct sets of pending tokens. The
  engine compares ids for equality and order, and a new one is always the
  largest. So a pending id is digested as its rank among those pending,
  a cancel's target as the rank of the operation it names (or as gone),
  and a chain id as its chain's rank. The counters `next_op_id` and
  `next_chain_id` are left out.
- **Steps.** The step counter is compared only with an operation's
  last-delivered step (equal or not) and with a zero-copy send's
  release step (reached or not). Those go in as a flag and as a distance
  from the current step; the counter is left out.
- **The packet log.** The lengths of the last packets sent, and their
  count, are kept only for tests that ask what a sender sent in one go.
  They are left out. Each socket's packet marks go in as offsets from what
  that socket has read, and only the live ones.
- **Dead request fields.** An idle or closed connection keeps its last
  request's token, times, lengths, status, parsed fields and chunked
  decoder. `start` and the next response write each of them before it is
  read, so for those connections only the connection-level fields go in.
- **Dead buffers.** `SimIo::digest_except(dead, d)` leaves out buffers
  whose owners write them before reading them again. These are the head
  buffers of idle or closed client connections (`Client::dead_buffers`),
  the buffers of free or accepting server connections
  (`Server::dead_buffers`), and the `GET`'s buffer once the driver has
  checked it.
- **Counters read only by getters.** The client's `connects`,
  `idle_closed` and `idle_dirty`, and the server's `accepted` and
  `closed`, are left out. The server's `requests` stays in: it goes into
  the request ids the server writes.

With these, the no-fault exploration visits 11,251 states, and its audit
finds nothing.

### Decision: Bound the space by faults, orders and kinds of fault (task 4.6)
The second technique is bounding. Even with no faults, the order of
delivery of a tick's ready completions makes 11,251 states, and two
receive faults in any order passed 3.3 million states before the state
limit stopped them. `Script::orders(n)` bounds those orders the way a
preemption bound bounds threads. A run may answer at most `n` picks other
than the first, and once they are spent a pick is answered 0 without
being asked. Each bound is printed in the report: an exploration covers
every run with up to `k` faults and `n` departures from the first order.

Measured on a 16-thread Mac, release build (states, time):

| Faults | Budget | Orders | States | Time | Cases reached |
|---|---|---|---|---|---|
| none | 0 | any | 11,251 | 6.0 s | |
| none | 0 | 2 / 3 / 4 | 215 / 1,113 / 3,680 | 0.2 / 1.3 / 2.7 s | |
| every kind | 1 | any | 863,276 | 69 s | |
| every kind | 1 | 1 / 2 / 3 | 2,748 / 22,078 / 103,041 | 1.0 / 3.9 / 9.8 s | the six one-fault cases |
| receive | 2 | any | > 3.3 million | stopped | |
| receive | 2 | 1 / 2 / 3 | 11,550 / 95,585 / 451,122 | 2.0 / 6.2 / 26 s | the two inside a body |
| send | 2 | 2 | 105,396 | 7.0 s | |
| every kind | 2 | 1 / 2 | 79,830 / 613,791 | 4.6 / 27 s | all eight |
| every kind | 2 | 3 | 2,745,718 | 135 s | all eight (`--full`) |

"Every kind" is connect refusals, resets, short sends, partial receives
and delays. "Receive" is partial receives and resets; "send" is short
sends and resets.

The pilot runs, in every `cargo test` (about 40 s here):
- no faults, up to 4 departures;
- one fault of any kind, up to 3 departures, reaching the six one-fault
  cases;
- two faults of any kind, up to 2 departures, reaching all eight cases.

Two long runs are `ignore`d and run by `scripts/test-explore.sh --full`:
- one fault in any order: 873,595 states, 75 s, the six one-fault cases;
- two faults with up to 3 departures: 2,745,718 states, 135 s, all eight
  cases.

The heavy explorations are `ignore`d in debug builds, which the workspace
tests in `test.yml` run several times over. The `explore` job in `ci.yml`
runs them in release, with the mutants (`scripts/test-explore.sh
--mutants`).

The mutant `http_idle_after_body_reset` is found with receive faults
only, a budget of 2 and one departure: 11,292 states in 1.9 s. Its
answers replay as an ordinary test.

Stateright folds the whole `State` into a 64-bit fingerprint, so two
distinct states collide with probability about `n² / 2⁶⁵`: around 3 in a
million at ten million states. The merge audit cannot see these
collisions, because they happen inside stateright. The risk is accepted
at the pilot's size and stated in the report. If an exploration grows
past 10⁸ states, the fork widens the fingerprint.

A digest that leaves out a field merges states that are different, and
the paths beyond them are never explored. The merge audit catches this.
The model keeps a map, shared across threads, from each quiet digest to
the first path that reached it. When a different path reaches the same
digest, both are extended by `audit_runs` (default 4) runs of
`audit_steps` (default 32) answers each: one run answers `0` every time,
the others take answers from a seeded `Prng`, and the same answers go to
both paths. If the decisions asked, the completions, the events or the
digests ever differ, the audit records both paths. Only the first merge
of each digest is audited. After the checker joins, the test fails if
the audit recorded anything. A 128-bit collision would look the same as
a missing field, so the audit covers it too.

### Decision: Properties are evaluated during replay
Stateright's properties are functions of `(&Model, &State)`. The real
state exists only during replay, so the driver checks the invariants at
each quiet point and stores them in `State::seen` as bits: which
invariants failed, and which coverage cases the last step reached. These
bits are compared, so a merge never hides a case reached by a different
path. The model's properties read the bits:

- **safety**: `always(|_, s| s.seen.broken == 0)`;
- **progress**: `always(|_, s| s.next.is_some() || s.seen.quiet_end)`.
  A run that ends with an operation pending or a call unanswered breaks
  it;
- **bounded progress**: `always(|_, s| !s.seen.cut && !s.seen.cycle)`.
  A state that reaches `steps_max` has no actions and is marked `cut`. A
  state that repeats a quiet digest on its own path is marked `cycle`.
  Both fail the run, so liveness is a bound, never `eventually`.
  `within_boundary` is not used, because it drops a state without
  checking it;
- **coverage**: one `sometimes` per case.

**Stopping and finishing.** Each scenario's `Bounds` sets stateright's
`timeout` and `target_state_count`. In the fork both stop a run on any
number of threads, and a stopped run leaves `is_done()` false (see
"Verified behaviour"). The test calls `assert_properties()`, which fails
in three cases: a run that did not finish ("model checking is
incomplete"), an `always` with a counterexample, and a `sometimes` with
no example. The adapter adds one check of its own, the merge audit, after
`join`.

A scenario marked `sampling` runs `spawn_simulation` instead, and its
report says it sampled.

**Counterexamples.** Several threads find failures fast, but the path
they report is not always the shortest. When an exploration fails, the
adapter runs the failing property again on one thread, which pops states
in FIFO order, with `finish_when(HasDiscoveries::AnyOf({name}))`, and
prints the shortest path. The rerun stops at its first discovery, which
lies no deeper than the first run's; it relies on the fork keeping the
first discovery of each property (above).

As built (`tests/explore/run.rs`), `check(&scenario)` returns the report
or a `Failure`, and `explore(&scenario)` panics with it:
- `NotCovered`: the time or state limit stopped the run;
- `Audit`: a merge behaved differently later;
- `Broken { property, answers }`: with the shortest answers;
- `NeverReached(case)`.

Tests match on the failure itself. `replay_broken(&scenario, &answers)`
names the properties the state those answers lead to breaks, with no
checker.

**The audit's horizon** is counted from the merge point, not from the
start. Two lists merged at one state may have taken different numbers of
steps to get there. Under the run's own bound on steps, the longer one
ran out first, and the audit reported a difference that was not there
(found by the toy with a bound of four steps). Each audited list is
continued past the end of its answers by `Script::beyond(seed)`, which
answers from a seeded sequence, in range for whatever is asked, so both
lists get the same answers as long as they ask the same decisions.

### Decision: Test-support code, stateright a development dependency only
Stateright comes from the fork (`marvin-hansen/stateright`), following
its `master` branch in `[workspace.dependencies]`:

```toml
stateright = { git = "https://github.com/marvin-hansen/stateright.git", branch = "master" }
```

It is named only under `[dev-dependencies]`, in the crates whose tests
use it (`longshore_common`, `longshore_http_client`, `longshore_mailbox`,
`longshore_s3`). `cargo package` leaves a git development dependency out
of the published manifest, and the package still verifies; this was
checked on a scratch crate. A fix pushed to the fork's `master` reaches
longshore with `cargo update -p stateright`, which moves only
`Cargo.lock`, so the manifest is never edited for a patch. Until then the
lock file holds builds to the commit they resolved.

The adapter is test-support source, not a crate: the `Scenario` trait,
`State`, the `Model` impl, the merge audit, reports, the replay helper,
and the history recorder for `loom` tests live in
`crates/longshore_common/tests/explore/`. Other crates' tests include it
with `#[path]`, as the S3 tests already include `store/common`. The
workspace stays at eleven crates, and no crate, published or not, has
stateright among its normal dependencies. The chooser and the digests
live in `longshore_common::sim` itself, because the simulator calls
them; they do not depend on stateright.

```rust
pub trait Scenario: Send + Sync + 'static {
    type Run;
    fn build(&self, chooser: Chooser) -> Self::Run;
    /// One step of the driver; `Ended` when there is nothing left to do.
    fn step(&self, run: &mut Self::Run) -> Stepped;
    fn digest(&self, run: &Self::Run, d: &mut Digester);
    /// Invariants and coverage at a quiet point.
    fn seen(&self, run: &Self::Run) -> Seen;
    fn properties(&self) -> &'static [Prop];
    fn bounds(&self) -> Bounds; // faults, steps_max, timeout, sampling
}
```

`Run` owns the world: the simulator, the machine, and the driver's
bookkeeping. The driver's own choices (which caller acts next, whether
time moves) go through the run's chooser like any other decision, with
`Kind::Pick`.

Alternatives:
- An unpublished adapter crate would hold stateright as a normal
  dependency.
- A `longshore_common` feature would give a published crate an optional
  stateright dependency, and `--all-features` builds and clippy runs
  would pull it in everywhere.

### Decision: The HTTP pilot
- **World:** `SimIo` with the client's limits from
  `tests/http/common/mod.rs`, two connections, the in-tree `Server`, and
  three requests (two `PUT` with small bodies, one `GET`) started at once,
  so the third waits for a connection.
- **Faults:** connect refused, reset, short send, partial receive,
  delay, and reordering of a tick's completions. Budget: two faults per
  run, reordering and delays included. A script that may hold back a
  completion without limit can hold the same one back for ever, which
  would surface as a false "not finished within `steps_max`". Seeded runs
  avoid that by never making a reordering certain (`REORDER_MOST`), and
  scripted ones by the budget. This was found while building the chooser:
  an echo whose list answered every other decision "yes" was held back
  without end.
- **Driver step:** `tick`; every completion goes to the client or the
  server by token; the client's `tick` for timeouts; time moves to the
  next deadline only when nothing is ready.
- **Invariants, at each quiet point:**
  - each request has ended at most once;
  - a response that ended well has the head and body the server sent for
    that request;
  - no connection carries two requests;
  - a connection the client saw fail is never used again;
  - the client's count in flight equals the requests started but not
    ended.
- **Progress:** at the end, every request has ended, the simulator has
  nothing pending, and every connection is idle or closed.
- **Coverage:** reset while sending, while receiving the head, and while
  receiving the body; a short send in the head and in the body; a
  partial receive in the head and in the body; a request that succeeds
  on a replacement connection. The chooser reports each fault it fires
  with its socket. The driver maps the socket to the connection's phase
  through a `sim`-only accessor on the client.
- **Test binary:** a separate one (`http_explore`), without the
  allocation guard that `tests/http/common` installs as the global
  allocator. The shared constants move to a module that does not install
  the guard.

### Decision: Mutants prove the checks can fail
Each exploration has at least one deliberate bug it must find, compiled
in only under `--cfg longshore_mutant="<name>"`:
- `http_idle_after_body_reset`: the client leaves a connection reset
  during a response body marked idle;
- `mailbox_tag_leaks_slot`: in the reference model, the receiver returns
  a detached caller's tag and never frees its slot, which the reference's
  slot property (every slot free or held by one holder, none lost) finds;
- `mailbox_double_stop`: the real queue's receiver forgets that it
  delivered `Stop` and delivers it again, which the one-thread
  exploration finds as a result that differs from the reference.

The reference frees a detached slot and returns its tag in one call, so
it cannot see their order. That the slot is free before the tag comes
back is checked on the real mailbox by the `loom` slot test
(`slots_detach_frees_slot_before_returning_tag`).

`scripts/test-explore.sh --mutants` builds each mutant and fails unless
its exploration fails. A mutant whose exploration passes means the
properties are too weak.

### Decision: The mailbox, in three parts
1. **Reference model.** A plain stateright `Model`. The state holds the
   queue (capacity two) as a list of messages and `Stop`; each slot as
   free, held, sent, answered or detached (with its tag); the waiters on
   the pool; the senders alive; and the stop and close flags. Actions,
   for each of three callers: `call` (take a slot or wait, then send),
   `try_send`, `stop`, poll the answer, drop the call. For the receiver:
   `try_recv`, `answer`, `begin_close`, `finish_close`. The properties
   are those of the spec. The model is also a `SequentialSpec` (below).
2. **Real mailbox on one thread.** A `Scenario` whose `Run` holds the
   real `mailbox_parked` pair and each caller's `CallFuture`, polled with
   a no-op waker. A step is one whole call; which caller or receiver
   acts, and which call it makes, is a `Kind::Pick` decision. After
   every step the driver runs the same call on the reference model and
   records a broken invariant if the results differ. The digest covers
   the mailbox's own state (atomics read with `Relaxed`, as one thread
   owns them all) and each caller's state. The audit checks it like any
   other.
3. **`loom` tests judged.** A `History<S: SequentialSpec>` wraps
   stateright's `LinearizabilityTester` in a `std::sync::Mutex`, not a
   `loom` one. `loom` runs one thread at a time and does not see std
   primitives, so recording adds no interleavings (verified above). A
   thread ID comes from a counter, set when the thread is spawned. The
   tester allows one call in flight per thread, and a `loom` thread
   makes one call at a time, so that fits. Each call in a `loom`
   test is wrapped: `on_invoke` before, `on_return` after. At the end of
   each interleaving the test asserts `is_consistent()`. On failure it
   prints the history and the serialization it tried. Blocking calls
   (`wait`, `recv_parked`) are split into an invoke and a return. The
   reference's `is_valid_step` rejects a return that could not have
   happened yet (an answer before `answer`), so the tester places it
   after the call that makes it possible. The S3 client's tests get a
   small spec of their own over `erase`, `store`, `buffer` and lane
   failure (results `Ok`, `Closed`, a void buffer). It is built on the
   mailbox reference.

If the tester finds a `loom` history with no valid order, either the
mailbox has a bug or its semantics are not linearizable as written.
Each case is decided when it is found: fix the code, or write the
semantics into the spec and the reference.

**As built (tasks 5.1–5.3).** The reference is
`tests/mailbox/reference.rs`. It has:
- two callers with `call` futures and a raw caller that uses
  `poll_one`, `send_slot` with a tag, `poll_answer`, `detach` and `give`
  (the S3 client's path);
- one `stop`, and one `try_send` without a slot per future caller;
- a receiver that runs `try_recv`, answers any received message, and
  closes in two phases;
- two slots and a queue of two.

Each operation follows the real code's path and returns what the real
call returns.

Its first check did not finish, for the same reason as the pool's:
incidental state.
- **Message lists.** The ghost lists of messages accepted, refused and
  taken, and the receiver's list of unanswered messages, were kept in
  arrival order. Each message is sent at most once, so these are now sets
  of bits, with one flag for a message taken twice. A message refused for
  a full queue and accepted on its retry is no longer counted as refused;
  the first finished check found that mistake in the ghost, not in the
  mailbox.
- **Coverage bits.** These were cumulative, which recorded history. They
  are now the last call's case: stateright checks `sometimes` on every
  state it visits.

The checks, all exhaustive within those bounds:
- **The reference (`mailbox_reference`):** 331,955 states, 0.12 s. All
  five properties hold and all five cases are reached. The mutant
  `mailbox_tag_leaks_slot` (a tag returned and its slot never freed) is
  found.
- **The real mailbox on one thread (`mailbox_explore`):** each step is a
  call the driver picks among those the reference allows, made on both,
  with the results compared. It covers 383,181 states in 2.5 s and
  matches the reference in every order. The mutant `mailbox_double_stop`
  (the receiver forgets it delivered `Stop`) is found as a difference
  from the reference, and its answers replay.

The digest of the real mailbox (`sim` feature, `Hash for Receiver`) takes
the queue's flags, count and waiting entries in order, the free stack and
each cell. It leaves out ring positions and counters, wakers, and the
pool's waiter queue, whose ids come from a process-wide counter and
differ between replays. With futures polled by hand, waiters decide only
whom a wake reaches, not what any call returns.

`Bounds::repeats_allowed` is new for a driver that chooses every call. A
poll still pending, or a receive from an empty queue, returns to the same
state, which is a merge, not a livelock.

**A call is not one atomic operation.** A `call` takes a slot, sends, and
later waits for its answer, while the receiver's take and answer happen
in between. No single point in the call can both enqueue the message and
return its answer. So the `loom` histories (tasks 5.4–5.6) record a call
as two operations. The first is a send, invoked when the call starts and
returning when it ends, so its point can fall wherever the real send
happened. The second is a wait, at the call's end, whose answer must be
there by then.

**The queue's histories (tasks 5.4, 5.5, 5.7, 5.8 in part).** The queue
tests in `tests/mailbox/model.rs` record every call through
`tests/explore/history.rs` and are judged against `tests/mailbox/seq.rs`.
Each recorded test also keeps its own assertions. Sender clones and drops
are recorded calls, because when the last sender drops changes what a
receive returns. Recording leaves the number of interleavings unchanged;
a test runs one body both ways and compares the counts.

The first run refused three histories, which come down to two behaviours
of the lock-free queue. Neither is a bug:
- **A drop not yet seen.** A `try_recv` found nothing after both senders'
  drops had completed. The receiver's read of the sender count is not
  ordered after those drops, so it may still see a sender alive.
- **A send not yet published.** A `try_recv` found nothing after a stop
  had completed, although a message accepted before that stop was still
  to come. A send is accepted when it takes its place in the ring and
  written there afterwards, and the stop came in between.

In both cases a receive that polls finds nothing ready while something is
on its way, and every accepted message still arrives before `Stop`.
Decided (5.8): the spec lets `try_recv` find nothing at any time, with no
effect. Every other result must fit some order of calls run one at a time.
`recv_parked` waits through both windows, so a message never delivered
still fails the tests that block or loop for it.
`tests/mailbox/seq_check.rs` shows that the spec still refuses a message
never sent, a send accepted after a completed stop, a `Stop` delivered
twice, and a blocking receive that returns nothing.

**The slots' histories.** The seven slot tests in `model/slots.rs`
record every call through `model/slots_record.rs` and are judged against
`tests/mailbox/seq_slots.rs`. The spec covers any number of mailboxes,
since `poll_many` takes slots from two.

A call is recorded as two operations that both span it, its send and its
wait, because `loom` may switch threads right after the work inside a
call, before the test records anything. A wait recorded only at the
call's end would be placed too late. A `wait` that took its answer and
freed the slot, then another caller's take, send and answer of that slot,
all before the first wait's record: no order explains that. The send goes
on the caller's thread id and the wait on a shadow id, so the two may
overlap. The wait can still only follow the send, since it needs the send
to have happened. A future polled once and dropped records its send and
an answer check the same way, then its drop.

All seven histories were consistent on the first run.
`tests/mailbox/seq_slots_check.rs` shows the spec still refuses a call
answered with a value never given, a wait that returns before any send,
one slot handed out twice, and a tag returned for a slot never detached.

The spec is more permissive than the code in two places:
- **A full queue.** When a call finds a slot but the queue full, the
  real future holds the slot and retries, while the spec's send waits
  without taking it.
- **A pending poll.** A poll that ends pending without sending is not
  tracked.

Both can make the spec accept a history the code could not give, but
neither can make it refuse one the code did give.

**The S3 client's histories (task 5.6).** The ten tests in
`longshore_s3/tests/client/model.rs` record every client call, and each
lane's I/O thread records its own failure around `Worker::abandon`.
They are judged against `tests/client/model/spec.rs`.

A caller sees little of the client: an erase or store ends `Ok` or
`Closed`, and a buffer comes back real or void. Which lane serves a call
is the client's own choice. So the spec says what those results can
mean, and no more:
- `Ok` only while some lane is open, and `Closed` only once some lane has
  failed;
- no more real buffers held at once than the lanes lend;
- a void buffer only from a failed lane, and a store with a void buffer
  always `Closed`.

That checks less than the mailbox's spec, but it catches what the tests
could not state one assertion at a time: an `Ok` after every lane had
failed, two callers holding the one buffer at once. Every buffer given
back is a recorded call, including those dropped at the end of a thread.
All ten histories are consistent. `tests/client/spec_check.rs` shows the
spec refuses each of those, and a `Closed` with no lane failed.

The design asked for the client's spec to be built on the mailbox
reference. It is not: the client's callers never see slots, a queue or
cells, only results and buffers, so the spec is written over what they
see.

## Risks / Trade-offs
- **The state space may be too large.** Two faults and reordering over
  three requests could reach millions of states, each costing a replay.
  → Measure first (task 4.6). Shrink with a smaller fault budget or a
  smaller pool. Bounds are set from measurement and written into this
  file. Symmetry is a last resort. BFS ignores stateright's
  `symmetry_fn`, so it would have to go into the digest, as a canonical
  order of connections or callers. The merge audit could then not feed
  the same answers to two merged paths, because an index picks
  different, non-corresponding items in permuted worlds. Symmetric
  merges would be audited by comparing the sets of canonical successor
  digests one step deep instead.
- **A digest that leaves out a field skips paths without saying so.** →
  The merge audit, the mutants, and the rule that a digest is reviewed
  whenever its struct changes (a test lists each digested struct's
  fields by name and fails when a field is added, so the change is
  seen).
- **Boundary sizes miss a bug at one exact split.** → Hegel property
  tests and the seeded simulator keep covering every size. The report
  names the abstraction.
- **Stateright's own bugs.** Four were found and are fixed in the fork,
  with regression tests there. → `Cargo.lock` holds the resolved commit.
  A clear bug found later is fixed in the fork with a test, pushed to
  `master`, and taken with `cargo update -p stateright`. The
  mutants check that stateright still finds what it should.
- **CI time.** → Explorations run in release, in parallel, in a CI job of
  their own beside `model`, with the time limit in `Bounds`. A scenario
  that outgrows its limit fails, and it is not quietly sampled.

## Migration Plan
- **Chooser:** swapped in behind the existing constructors. `SimIo::new(limits, seed, faults)` keeps its signature and builds `Chooser::Seeded`, and a new `SimIo::with_chooser` takes either kind. The trace-hash tests and every seeded test run unchanged before anything else lands.
- **Loom tests:** they keep running from `scripts/test-model.sh`; recording is added to them one file at a time.
- **Rollback:** remove `crates/longshore_common/tests/explore/`, the explorations and the `stateright` dev-dependencies. The chooser can stay, since seeded runs are unchanged.

## Open Questions
- **Bounds:** do two faults, reorderings counted among them, fit the CI time limit for the HTTP pilot? If not, lower the budget before shrinking the pool.
- **Linearizability:** are `stop` and `close` linearizable as the mailbox implements them, or does one of them need weaker semantics in the reference?
- **Loom scenarios:** should the operation sequences the one-thread exploration finds interesting become generated `loom` scenarios in a later change, so the memory orderings are checked on them too?
