# Change: Move the write-ahead log and VSR to UltraGraphDB

## Why
`longshore_wal`, and the replication planned on it (`add-vsr`), are
database logic in a library that is meant to give generic I/O
(carverauto/longshore#96). Their only user is UltraGraphDB, which already
specifies an ordered-log interface whose local implementation is a
write-ahead log and whose stage-8 implementation is VSR. Both belong
there, built on longshore's generic crates.

## What Changes
- **BREAKING (unpublished crate):** `crates/longshore_wal` leaves the
  workspace. Its git history moves with it into UltraGraphDB, as do its
  benchmark programs (`wal_bench`, `wal_uring`, `bench/spikes/wal`), its fuzz targets
  (`wal_blocks`, `wal_open`), its measurements (`bench/results/wal-*`) and
  `docs/wal.md`. It was `publish = false` and not re-exported, so no
  published API changes.
- The `add-vsr` change and the design notes `VSR Distribution Protocol.md`,
  `vsr-checking.md` and `vsr-verification.md` move to UltraGraphDB's
  `openspec/`. longshore plans no replication.
- The explorer (`crates/longshore_common/tests/explore`, which eight test
  crates include by `#[path]`) becomes a crate of its own, `longshore_explore`,
  with `publish = false`. longshore's explorations use it as a dependency. So
  does UltraGraphDB's WAL, through a git dependency on this repository. This
  also replaces the eight copies the compiler builds today with one crate.
- The `ultrastate_graph` workspace dependency goes, since the WAL was its
  only user.
- `write-ahead-log` is removed as a capability. In `model-checking`,
  *Log explored* is removed, *Coverage from a statechart* loses its
  sentence naming the WAL's machine as the first (it stays for the
  machines `add-http2` plans), and the explorer's form as a crate is
  added.
- `openspec/project.md`, `README.md`, `docs/testing.md`,
  `.cargo/mutants.toml`, `scripts/test-explore.sh`,
  `scripts/test-mutants.sh`, `scripts/changed_test.py`, `fuzz/` and
  `longshore-bench` drop the WAL and pick up the explorer's new path.
- Archived changes (`2026-12-07-add-wal`, `2026-12-08-add-statechart`) stay
  in place as the record of what was built here.

## Impact
- Affected specs: `write-ahead-log` (removed), `model-checking`
- Affected code: `crates/longshore_wal` (removed), `crates/longshore_explore`
  (new), the tests that include the explorer in `longshore_common`,
  `longshore_file`, `longshore_http_client`, `longshore_mailbox`,
  `longshore_s3`, `longshore_s3_cache`, `longshore_stream` and
  `longshore_tcp`, `crates/longshore-bench`, `fuzz/`, `scripts/`, workspace
  `Cargo.toml`
- Other repository: UltraGraphDB (`../ultragraphdb`) receives the crate, its
  history, its checks and the VSR plan. Its own rules leave every commit
  there to its maintainer, so this change prepares that work and that
  repository records it in a change of its own.
