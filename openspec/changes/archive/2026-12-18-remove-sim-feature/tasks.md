## 0. Before work
- [x] 0.1 Branch `remove-sim-feature` from `main`
- [x] 0.2 Record the baseline at its first commit: the names of all tests (`-- --list` in each build CI runs), the trace hashes, the states and time of every exploration, and the 17 deliberate bugs found, on macOS and in the Linux container

## 1. The digest as ordinary code
- [x] 1.1 `longshore_common::digest`: `Digest`, `Digester` and `digest_of` in every build; the engine's digest for any world that has one; the documentation says what it is for and that its value is not stable
- [x] 1.2 `Engine::limits`, `ListenOpts::reuse_port`, `Engine::reset_for_power_loss` and `files::span_at` public
- [x] 1.3 The digests of `longshore_file`, `longshore_http_client`, `longshore_mailbox`, `longshore_s3`, `longshore_s3_cache`, `longshore_stream` and `longshore_tcp` without the feature; the three files of the `check` modules for any `Io` that has a digest
- [x] 1.4 `heard` and its fold under `seeded-tls`

## 2. The simulator as a crate
- [x] 2.1 `git mv` `crates/longshore_common/src/sim` and `tests/sim` to `crates/longshore_sim`; `publish = false`, license headers, README, lints
- [x] 2.2 `SimIo` as a type of its own that hands on every method of `Io` and the digest; `clippy::missing_trait_methods` denied for it
- [x] 2.3 `longshore_explore`, `longshore-bench`, `fuzz/` and the tests of every crate name `longshore_sim`
- [x] 2.4 The feature `sim`, the dependencies of eight crates on themselves, and `longshore::sim` go

## 3. The tests under the feature
- [x] 3.1 Go through the 43 files: remove the condition where a test is worth keeping
- [x] 3.2 Delete the others in a commit that names each and says why

## 4. Scripts, CI and documents
- [x] 4.1 `ci.yml`, `docs.yml`, `scripts/test-explore.sh`, `scripts/linux-checks.sh`, `scripts/test-linux.sh`, and the docs.rs settings without `sim`
- [x] 4.2 `scripts/check-package-dev-deps.sh` also refuses `longshore_sim` and `ultrastate_sim` in a packaged manifest; plant each once and see it fail
- [x] 4.3 `README.md`, `docs/io.md`, `docs/design.md`, `docs/testing.md`, `crates/longshore_common/README.md`, `openspec/project.md`; `docs/io.md` shows how another program takes the simulator
- [x] 4.4 `rg 'feature.*"sim"|longshore(_common)?::sim|/sim\b'` outside `openspec/changes/archive` finds nothing unexplained

## 5. The first comparison
- [x] 5.1 Against 0.2: no test missing but those of 3.2, the same trace hashes, the same states, the 17 bugs found; the times noted
- [x] 5.2 fmt, clippy with `--all-features` and `--no-default-features` and under `--cfg longshore_explore`, `scripts/license-headers.py --check`, docs, `cargo package` of every published crate
- [x] 5.3 Merge into `main`

## 6. The disk and the chooser from UltraState (needs `ultrastate_sim` on UltraState's `main`)
- [x] 6.1 `longshore_sim` names `ultrastate_sim` by the branch `main`; both lock files hold the commit
- [x] 6.2 The adapter from Longshore's operations, buffers and error numbers to the disk's calls; the simulator's own disk and chooser go, and those of their tests that UltraState has
- [x] 6.3 `longshore_explore` uses the shared chooser and aborts when a run departs from its list
- [x] 6.4 The explorations of `Files` fail if an unsynced write was made durable for want of room; a list made too small on purpose shows it
- [x] 6.5 `NOTICE` and `scripts/test-explore.sh` (`--cfg ultrastate_explore`) updated
- [x] 6.6 Compare with 0.2 again, as in 5.1 and 5.2

## 7. Delivery
- [x] 7.1 The release notes of 0.5.0 (in #103) name the feature's removal and the git dependency to use instead
- [x] 7.2 Moved to UltraGraphDB: task 3.5 of its change `stage-6-5-tile-store` says what changes when it next raises its commit
- [x] 7.3 `openspec validate remove-sim-feature --strict`, merge, and archive this change

## 8. Longshore's explorations on ultrastate_sweep
- [x] 8.1 `ultrastate_sweep` audits a first merge by behaviour where worlds cannot be compared whole (UltraState `78050c4`)
- [x] 8.2 The explorations of seven crates on `ultrastate_sweep`, by the branch `main` like `ultrastate_sim`; both from one commit in the lock file
- [x] 8.3 `crates/longshore_explore`, the explorer's toy test (`longshore_sim`'s `sim_explore`) and the stateright fork go; the loom histories on its linearizability tester
- [x] 8.4 `scripts/check-package-dev-deps.sh` also refuses `ultrastate_sweep`; planted once
- [x] 8.5 Scripts, CI, docs, `openspec/project.md` and the specs name `ultrastate_sweep`
- [x] 8.6 Compare with `86f7bdd5`: the tests listed, the trace hashes, the states covered and generated, the nine bugs outside the cache (at the user's decision, the cache's explorations are not compared and all 17 bugs run in CI); fmt, clippy, licence headers, docs, MSRV
