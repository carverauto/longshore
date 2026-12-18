## Context
The simulator is 7,832 lines in `longshore_common::sim`: a chooser that
answers every random decision, a disk, sockets, a link for packets, and the
digest of all of it. Since `add-stateright-checking` and
`add-protocol-explorations`, eight crates also implement a digest of their
own private state, behind the same feature.

**Why the digest is behind the feature today.** `add-stateright-checking`
wanted production builds to gain "no `Hash` impl and no public API", and the
digest lay next to the simulator, which already had a feature.
`add-protocol-explorations` added that a partial view must not be taken for
an ordinary hash; that is met by `Digest` being a trait of its own. No cost
was measured. The maintainer dropped the requirement on 2026-12-17.

**Tried on a copy of `8ea679a8`.** `longshore_common` was split from the
simulator:
- The simulator used private fields in 92 places, nearly all with a public
  getter or constructor. What is missing is listed under *The simulator as a
  crate*.
- All 288 tests of the two crates pass, the trace hashes included, with
  another import and without their condition.
- 4 of these tests had first disappeared without a failure, as they are
  under `feature = "sim"` themselves.

## Goals / Non-Goals
- Goals:
  - no simulator in a published crate, and no Cargo feature for one
  - one simulated disk for Longshore, UltraState and UltraGraphDB
  - the same trace hashes, the same states in every exploration, and the same
    deliberate bugs found
- Non-Goals:
  - new faults or a new behaviour of the disk
  - Longshore's explorer replaced by UltraState's
  - the contract suites (`io::contract` and the `check` modules) out of the
    published crates; they can follow the same way later
  - the correctness of `longshore_s3_cache`, which is verified later; here its
    explorations only have to give the same results before and after

## Decisions
- **The simulator as a crate.** `crates/longshore_sim` holds the simulator's
  files, moved with `git mv`, `sim.rs` becoming `lib.rs`, and the 47 test
  files of `longshore_common/tests/sim`. It follows `longshore_explore`:
  `publish = false`, named by path under `[dev-dependencies]`, and left out of
  packaged manifests. `longshore_common`'s own tests name it, a cycle that
  Cargo allows. `longshore_common` gives it what it lacks: the getters
  `ListenOpts::reuse_port` and `Engine::limits`, `Engine::reset_for_power_loss`
  and `files::span_at` made public. The packet link gets its own copy of the
  trace's hash step.
  - Alternative: an optional dependency. Cargo refuses to publish a crate
    with an optional dependency on an unpublished one.
- **`SimIo` as a type of its own.** Rust allows no methods on a type of
  another crate, so `SimIo` holds an `Engine<Virtual>` and gives access to it.
  It hands every call of `Io` and the digest on. 11 of the 22 methods of `Io`
  have a default body: if one of them is not handed on, the code compiles and
  behaves differently. `clippy::missing_trait_methods` is denied for this
  implementation and reports it. That was tried with `take_ring_full` left
  out.
- **The digest is ordinary code.** `Digest`, `Digester` and `digest_of` move
  to `longshore_common::digest`. The digest of an engine works for any world
  that has one, and the three files that name `SimIo`
  (`longshore_file/src/check/{rig,spy}_digest.rs`,
  `longshore_tcp/src/check/digest.rs`) work for any `Io` that has one.
  - Cost: the example `many_threads` with `ring` has 1,506,664 bytes of code
    without the feature and 1,506,344 with it.
  - Public API: the trait and its implementations, `client::Phase`,
    `Client::phases`, `dead_buffers` of `Client` and `Server`, and
    `Stream::live` are now in every build. Their documentation says that they are for tests and model
    checkers, and that a digest's value can change with any release.
  - Alternative: the digest under `--cfg longshore_explore`. Ordinary tests
    take digests too, and would need a second build of everything.
- **`heard` under `seeded-tls`.** A stream folds its handshake's bytes into
  this field, as rustls cannot be looked into. The fold stands for the state
  only if the handshake's randomness is seeded, and every exploration over TLS
  turns that feature on already. With the field moved, the three explorations
  of the TLS stream that run by default cover the same states as before:
  3,946, 24,813 and 31,841.
  - Alternative: `--cfg longshore_explore`. It takes diagnostics out; this
    would be the first thing it puts in.
- **Tests under the feature.** 43 test files ask for `feature = "sim"`, in 264
  places. 133 of the 300 end-to-end tests and 4 of `longshore_common` exist
  only with it. Without the feature they would be gone, and every run would
  still pass. Each loses its condition or is deleted in a commit that names
  it, and the list of all tests is compared before and after.
- **The disk and the chooser from `ultrastate_sim`.** This is the second step,
  once UltraState has the crate on `main`. `longshore_sim` keeps what belongs
  to Longshore: operations, buffers, completions, sockets, and the error
  numbers of Linux. The explorer uses the same chooser, and aborts as
  before when a run departs from its list of answers.
  - The dependency names the branch `main`, and the lock files of the
    workspace and of `fuzz/` hold the commit. `cargo update -p ultrastate_sim` is a commit of its own, checked
    against the trace hashes.
  - Every project names the branch and none a commit: to Cargo, the two would
    be two crates with different types.
  - UltraState's `--cfg ultrastate_explore` does for the disk what
    `--cfg longshore_explore` does here. The scripts set both.
  - Until this step, Longshore's own disk is untouched.
- **The explorer from `ultrastate_sweep`.** The explorations run on
  UltraState's explorer, a port of stateright 0.31 with the techniques of
  `longshore_explore`; the crate `longshore_explore` and the stateright
  fork go. It is named like `ultrastate_sim`, by the branch `main` and as
  a development dependency only, so both resolve to one commit.
  - A scenario's world is kept in the arena, or, for the TLS stream
    (AWS-LC's memory), put back by running its answers again
    (`explore_replayed`).
  - Longshore's objects have no equality, so a first merge is audited by
    behaviour: both lists are followed on alike in four runs of 32 quiet
    points, as `longshore_explore` did. Its digest is folded into the
    explorer's.
  - The time limits of the cache's explorations still scale by
    `LONGSHORE_EXPLORE_TIME_SCALE`, now in the cache's own tests.
  - The loom histories are judged by its linearizability tester; each
    test binary holds a copy of the history recorder.
  - The cfg `longshore_explore` keeps its name: it is a build setting, not
    the crate.
- **A full list of unsynced writes.** The disk then makes the oldest write
  durable, as `simulated-disk` says, and no power loss can undo it any more.
  Random tests can live with that, but an exploration would claim more than it
  covered. The disk counts these writes, and the explorations of `Files` fail
  if there are any. With an alarm built into a copy, the explorations of
  `Files` that run by default never filled the list. Those of the cache get
  the check when the cache is verified.
- **Users of the simulator.** A program that tests its own protocol on the
  simulator names `longshore_sim` as a git dependency. It then takes
  Longshore's other crates from this repository as well, since Cargo sees
  `longshore_common` from crates.io and from git as two crates. UltraGraphDB
  already does so.

## Risks / Trade-offs
- **A program on crates.io loses the simulator.** → The release notes say
  so, with the git dependency to use instead. It was not checked whether
  ServiceRadar's tests turn `sim` on.
- **A test disappears and nothing fails.** → The names of all tests are
  compared, not only their results.
- **A trace hash or a count of states changes.** → The two steps are separate,
  and each is compared with the state before the first.
- **The explorations get slower.** CI has time limits, and the disk's digest is
  taken at every quiet point. → Their times are recorded and compared.
- **Tests need UltraState's repository** over the network. → Only tests do;
  the published crates do not name it.

## Migration Plan
1. The feature goes and `longshore_sim` comes, with the disk as it is. A
   release is possible after this step.
2. `longshore_sim` rests on `ultrastate_sim`. The disk's files and their own
   tests leave this repository; the tests through `SimIo` stay.
3. The explorations move to `ultrastate_sweep`, and `longshore_explore`
   and the stateright fork go.

Going back from any step is a revert; no data and no format changes.
