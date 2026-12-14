# Change: The start's directory sync replaces the retraction of a stop's mark

## Why
A start that took back the log of a planned stop wrote over the stop's mark, and synced that, before it wrote a chunk: a power loss afterwards could otherwise bring back the old log, mark and all, while chunks had been written since. Since `update-cache-log-dir-sync` the start renames its own log over the old one and syncs the directory before the tier is ready, which is before any chunk is written. From then on the marked log is gone for good; until then no chunk is written and the marked log is as true as it was. The retraction guards nothing any more. Its deliberate bug, `cache_mark_not_retracted`, can no longer be found, and the CI exploration of deliberate bugs fails on it.

## What Changes
- A start no longer writes over the mark of the log it takes back, and no longer syncs the old log for it: one write and one sync fewer per start after a planned stop.
- The log format's record for a retracted mark (tag 6) is no longer written or read.
- The deliberate bug moves to what now carries the guarantee: `cache_start_dir_not_synced` makes the tier ready before the start's directory sync, and the explorations of planned stops must find it.

## Impact
- Affected specs: cache-storage (MODIFIED: A planned stop survives a reboot)
- Affected code: `crates/longshore_s3_cache/src/store/{boot,format,logfile,replay,digest}.rs`, their unit tests, `tests/store/marked.rs`, `tests/explore/main.rs`, `scripts/test-explore.sh`, the workspace `Cargo.toml` (mutant names), the crate's docs
