# Change: Remove the experimental S3 cache

## Why
The S3 cache (`longshore_s3_cache`) is buggy and nobody uses it
(carverauto/longshore#105). It was never published and never left the
experimental stage, so it costs CI time and upkeep and gives nothing back.

The last failing Fuzz run (2026-12-18, `cache_equiv`) was one of its bugs: a
relayed HEAD that had waited for a free chunk had its connection closed with
no answer, because `forward_read` did not allow for that state. The bug is in
the cache alone, so it goes with the crate and is not fixed first.

## What Changes
- `crates/longshore_s3_cache` leaves the workspace, with its program
  `longshore-cached`. It was `publish = false` and not re-exported, so no
  published API changes.
- With it go its real-kernel check (`cache_uring`), its seven fuzz targets
  (`cache_*`; the Fuzz workflow takes its list from `fuzz/Cargo.toml`), its
  explorations, deliberate bugs and loom model, its mutation testing, its CI
  jobs and its Kubernetes example (`deploy/cache`).
- `scripts/test-explore.sh --part` takes `explorations` or `mutants`; `rest`
  and `cache` are gone.
- The `cache-*` capabilities are removed. Mutation testing of the other
  crates, which `cache-verification` specified, moves to `model-checking`.
- The pending change `verify-s3-cache` is dropped.
- Kept: `longshore_s3`'s published `Builder::cache` and the routing behind it
  (`high-level-client`, *Reading through a cache*), whose removal would be a
  breaking change of its own; the measurements (`bench/results/cache-*`) and
  the design note (`openspec/notes/s3-cache`), as records.

## Impact
- Affected specs: `cache-cluster`, `cache-consistency`, `cache-filling`,
  `cache-serving`, `cache-storage`, `cache-verification` (removed),
  `model-checking`
- Affected code: `crates/longshore_s3_cache` (removed), `crates/longshore-bench`,
  `fuzz/`, `deploy/cache` (removed), `scripts/`, `.github/workflows/`,
  `.cargo/mutants.toml`, `docs/`, workspace `Cargo.toml` and lock files
