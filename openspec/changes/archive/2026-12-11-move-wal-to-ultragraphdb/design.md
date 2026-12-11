## Context
`longshore_wal` (about 27,000 lines in 148 files, `add-wal`, archived
2026-12-07) is a write-ahead log over `longshore_file`. It is the only
longshore crate that uses `ultrastate_graph`, it is the journal that
`add-vsr` plans for `longshore_vsr`, and its explorations include the
explorer by `#[path = "../../../longshore_common/tests/explore/mod.rs"]`.
UltraGraphDB (`../ultragraphdb`) does not depend on longshore yet. It is
an edition-2024 workspace built by both Cargo and Bazel, and its
`AGENTS.md` forbids agents to commit or delete there. crates.io has the
longshore crates at 0.4.0, while the WAL needs the workspace's 0.5.0.

Decided with the maintainer on 2026-12-11: VSR moves with the WAL;
UltraGraphDB takes longshore as a git dependency; the explorer becomes an
unpublished crate; the WAL's history is kept.

## Goals / Non-Goals
- Goals: longshore holds no log or replication logic. The WAL arrives in
  UltraGraphDB with its history, and passes there every check it passed
  here: units, properties, allocation, contract, explorations with their
  deliberate bugs, the mutation run, fuzzing and the real-kernel run.
  longshore's own explorations are unchanged in what they visit.
- Non-Goals: changing the WAL's behaviour or API; replacing UltraGraphDB's
  compio `ultragraphdb_transactions_log` with it (a stage of UltraGraphDB's
  own); building VSR; publishing any crate.

## Decisions
- **The explorer as a crate.** `crates/longshore_explore` holds the
  explorer's files moved with `git mv`, with `src/lib.rs` taking the place
  of `mod.rs`. Its public API is what `mod.rs` exports today. The arena
  allocator stays a type the test binary installs with
  `#[global_allocator]`, since a library cannot install it. It depends on
  `longshore_common` (`sim`) and on the stateright fork, so it is
  `publish = false`, and published crates name it only under
  `[dev-dependencies]` by path, which `cargo package` leaves out.
  `longshore_common`'s own `sim_explore` makes a dev-dependency cycle. Cargo
  allows that, and its integration tests link one `longshore_common`.
  - Alternatives: a copy in UltraGraphDB (two copies that drift); a public
    module of `longshore_common` behind a feature (a published crate cannot
    carry the stateright git dependency, even as an optional one).
- **The dependency direction.** UltraGraphDB names `longshore_common`,
  `longshore_crc`, `longshore_file` and `longshore_explore` as git
  dependencies on `https://github.com/carverauto/longshore.git`, branch
  `main`, with the commit pinned in `Cargo.lock` and in Bazel's crate
  universe. While both sides are in review, a `[patch]` to the branch of
  this change lets UltraGraphDB build against it, and that patch is
  dropped once this change is on `main`. `ultrastate_graph` and stateright
  are git dependencies there already, or become so; UltraGraphDB owns
  ultrastate.
- **Configuration flags.** The WAL's explored and mutant builds use
  `--cfg longshore_explore` (which also compiles out `longshore_common`'s
  diagnostics) and `--cfg longshore_mutant="wal_*"`. RUSTFLAGS reach git
  dependencies too, so the flags keep working. The WAL's own mutant flag
  may be renamed to UltraGraphDB's convention there, but
  `longshore_explore` keeps its name, because it belongs to
  `longshore_common`.
- **History.** In a scratch clone, `git filter-repo` keeps the WAL's paths
  (the crate, its bench programs, fuzz targets, results, `docs/wal.md`,
  `add-vsr` and the VSR notes) and renames them to their places in
  UltraGraphDB. The result is a branch that UltraGraphDB's maintainer merges
  with `--allow-unrelated-histories`. Follow-up edits (edition 2024, Bazel,
  names) are prepared as ordinary changes on top of it.
- **The place in UltraGraphDB.** The default is
  `ultragraphdb_transactions/ultragraphdb_transactions_wal`, next to the
  compio log it is to replace. The VSR plan goes to `openspec/changes/` and
  the three notes to `openspec/designs/`. UltraGraphDB's maintainer may
  rename both to that repository's stage convention.
- **Order of landing.** (1) This change, with `longshore_explore` added and
  the WAL still present, is verified. (2) The UltraGraphDB side is prepared
  and passes against this branch. (3) This change removes the WAL and goes
  through the gate, the fork and upstream. (4) UltraGraphDB pins upstream
  `main` and its maintainer commits. At no point is the WAL in neither
  repository.

## Risks / Trade-offs
- **Explorer digests shift with the move.** The explorer becomes a crate
  instead of a module, so a digest that involves type or path names could
  change. → Every exploration of a touched crate runs before and after on
  macOS and in the Linux container, and the state counts must match.
- **Copyright notices.** The WAL's files carry "Copyright 2026 Carver
  Automation Corporation". Apache-2.0 requires that notices be kept. → The
  notices stay, and the crate is listed in UltraGraphDB's `ATTRIBUTION.md`.
  Rewriting the notices is the copyright holder's call, not this change's.
- **Version drift.** UltraGraphDB pins `hegeltest` 0.52 and longshore pins
  0.54. → The WAL's property tests are run under UltraGraphDB's version,
  and the version is raised there if they need it.
- **A git dependency on a moving `main`.** → The pin in `Cargo.lock` holds
  it, and only `cargo update -p` moves it, as for ultrastate today.

## Migration Plan
No published API changes. Anyone building the WAL from this repository
builds it from UltraGraphDB instead. Rollback before step (3) is to drop the
branch. After it, `git revert -m 1` of the merge restores the crate.

## Open Questions
- The crate's name and the change's name in UltraGraphDB's stage scheme.
- Whether UltraGraphDB's `write-ahead-log` spec takes the WAL's
  requirements in the change that receives it, or when it replaces the
  compio log.
