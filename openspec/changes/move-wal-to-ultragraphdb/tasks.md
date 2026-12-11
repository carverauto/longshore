## 0. Before work
- [ ] 0.1 Branch `move-wal-to-ultragraphdb` from `main`
- [ ] 0.2 Record the baseline: state counts and timings of every exploration of the eight crates that include the explorer, plus the WAL's, on macOS and in the Linux container

## 1. The explorer as a crate
- [ ] 1.1 `git mv` `crates/longshore_common/tests/explore` to `crates/longshore_explore/src` (`mod.rs` → `lib.rs`), `publish = false`, license headers, README
- [ ] 1.2 Replace the eight `#[path = ".../explore/mod.rs"]` includes (`longshore_common`, `longshore_file`, `longshore_http_client`, `longshore_mailbox`, `longshore_s3`, `longshore_s3_cache`, `longshore_stream`, `longshore_tcp`) and the WAL's with a dev-dependency; each binary installs the arena with `#[global_allocator]`
- [ ] 1.3 Update `scripts/changed_test.py`, `scripts/test-explore.sh`, `scripts/check-package-dev-deps.sh` if they name the path, and `docs/testing.md`
- [ ] 1.4 Run the explorations of the touched crates with their deliberate bugs on macOS and in the Linux container; state counts equal the baseline from 0.2
- [ ] 1.5 `cargo package` dry run of every published crate: none names `longshore_explore`

## 2. The history for UltraGraphDB
- [ ] 2.1 In a scratch clone, run `git filter-repo` over the WAL's paths (crate, `wal_bench`, `wal_uring`, `fuzz/fuzz_targets/wal_*`, `bench/results/wal-*`, `docs/wal.md`, `openspec/changes/add-vsr`, the three VSR notes), renamed to their UltraGraphDB places
- [ ] 2.2 Check the result: every file's content equals the source's at the branch point, and `git log --follow` reaches `add-wal`'s first commit

## 3. UltraGraphDB side (prepared; its maintainer commits)
- [ ] 3.1 Draft UltraGraphDB's change (name in its stage scheme) recording the arrival of the WAL and of the VSR plan
- [ ] 3.2 Workspace: the crate as a member; git dependencies on longshore (`longshore_common`, `longshore_crc`, `longshore_file`, `longshore_explore`), ultrastate and the stateright fork; a temporary `[patch]` to this branch
- [ ] 3.3 Edition 2024, UltraGraphDB's lints and `clippy.toml`, the crate's `BUILD.bazel` and its git crates in Bazel's crate universe, `ATTRIBUTION.md`
- [ ] 3.4 Bench programs, fuzz targets into UltraGraphDB's `fuzz/` workspace, exploration and mutation runs into its `makefile`
- [ ] 3.5 Run there: units, properties, allocation, contract, explorations with all 21 deliberate bugs (macOS and Linux container), the WAL's mutation run, both fuzz targets briefly, and `wal_uring` on a Linux kernel
- [ ] 3.6 Move `add-vsr` into `openspec/changes/` and the VSR notes into `openspec/designs/`, renaming `longshore_vsr` and `longshore_wal` to their UltraGraphDB names
- [ ] 3.7 Hand the merge of 2.1 and the prepared commits to the maintainer, with messages

## 4. Removal from longshore
- [ ] 4.1 `git rm` `crates/longshore_wal`, `wal_bench`, `wal_uring`, `fuzz/fuzz_targets/wal_*`, `bench/results/wal-*`, `docs/wal.md`; remove them from the workspace, `longshore-bench`, `fuzz/Cargo.toml` and both lock files
- [ ] 4.2 Drop the `ultrastate_graph` workspace dependency; drop the WAL from `.cargo/mutants.toml`, `scripts/test-explore.sh`, `scripts/test-mutants.sh`
- [ ] 4.3 Remove `openspec/changes/add-vsr` and the three VSR notes
- [ ] 4.4 Update `openspec/project.md` (purpose's crate count, tech stack, architecture, testing strategy), `README.md`, `docs/testing.md`
- [ ] 4.5 `rg -i "longshore_wal|longshore_vsr|ultrastate"` outside `openspec/changes/archive` finds nothing unexplained

## 5. Checks and delivery
- [ ] 5.1 fmt, clippy with `--all-features` and `--no-default-features`, `scripts/license-headers.py --check`, docs, tests of the touched crates, `openspec validate move-wal-to-ultragraphdb --strict`
- [ ] 5.2 no-mistakes gate with its PR against the fork, merged; then the upstream PR closing #96
- [ ] 5.3 UltraGraphDB drops the `[patch]` and pins upstream `main`; its maintainer commits
- [ ] 5.4 Archive this change
