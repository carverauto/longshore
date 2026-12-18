# Change: Remove the feature `sim`; the simulator becomes a crate for tests

## Why
The feature `sim` turns on four things that do not belong together: the
simulator, the digest of a state, a field of a TLS stream that only
explorations read, and the engine's reset after a power loss. Cargo turns a
feature on for a whole program as soon as one crate asks for it, so one
crate's test tool changes the types of another. Nine crates carry the
feature, eight of them name themselves as a development dependency to turn
it on, and the published crates hold a simulator that only tests use.

UltraState needs the same simulated disk, and UltraGraphDB is about to
extend one of its own. The disk moves to UltraState, in the crate
`ultrastate_sim` (UltraState's change `move-the-simulator`), and all three
projects use it from there.

## What Changes
- **BREAKING:** the feature `sim` goes from all nine crates, and with it
  `longshore_common::sim` and `longshore::sim`.
- The simulator moves into a new crate, `longshore_sim`, with
  `publish = false`. Published crates name it only under
  `[dev-dependencies]` by path.
- `SimIo` becomes a type of its own instead of another name for
  `Engine<Virtual>`. Its methods stay as they are.
- The digest of a state becomes ordinary code, compiled in every build, in
  `longshore_common::digest`. The requirement that no build without `sim`
  holds it is dropped.
- What a TLS stream keeps of its handshake for its digest (`heard`) moves
  under the feature `seeded-tls`, without which it says nothing.
- Tests under `feature = "sim"` lose that condition if they are worth
  keeping, and are deleted on purpose otherwise.
- `longshore_sim` then takes its disk and its chooser from `ultrastate_sim`,
  by the branch `main` of UltraState's repository, with the commit in the
  lock files. After UltraState's first public release it names the version.
- The disk counts the unsynced writes it makes durable because its list of
  them is full, and the explorations of `Files` fail if there are any.
- The explorations run on UltraState's explorer, `ultrastate_sweep`, by
  the same branch as `ultrastate_sim`. The crate `longshore_explore` and
  the stateright fork go.
- `add-http2` no longer plans its test server behind `sim`: it becomes an
  ordinary module, as `longshore_http_client::server` is.

## Impact
- Affected specs: `io-backends`, `simulated-disk`, `model-checking`,
  `tls-providers`, `core-mailbox`, `cache-verification`
- Affected code: `crates/longshore_sim` (new), `crates/longshore_common`
  (`sim` leaves, `digest` stays), the digests of `longshore_file`,
  `longshore_http_client`, `longshore_mailbox`, `longshore_s3`,
  `longshore_s3_cache`, `longshore_stream` and `longshore_tcp`,
  `crates/longshore_explore` (removed), `crates/longshore-bench`, `fuzz/`,
  the explorations of seven crates, and 267
  files of tests, benchmarks and fuzzing targets that import the simulator
- Affected scripts and documents: `ci.yml`, `docs.yml`,
  `scripts/test-explore.sh`, `scripts/linux-checks.sh`,
  `scripts/test-linux.sh`, `scripts/check-package-dev-deps.sh`, `README.md`,
  `docs/io.md`, `docs/design.md`, `crates/longshore_common/README.md`,
  `openspec/project.md`, and the crates' docs.rs settings
- Whoever uses the simulator from crates.io has to take it from this
  repository (design.md, *Users of the simulator*). 0.5.0 is not released
  yet, so the change can go out with it.
- Protocol code, the ring and the portable backend do not change.
