# Change: The cache syncs its log's directory when a new log takes the old one's place

## Why
A start of the cache, and a rewrite of its log while it runs, write a new
log under a temporary name and rename it over the old one, and nothing but
a planned stop syncs the directory. A file renamed over is kept until its
directory is synced, so starts that follow one another with no planned
stop between them leave every log they replaced on the disk. On the
simulated disk the scheduled fuzzing found this: fifteen restarts in a row
used every file the disk has, and the sixteenth start's tier went off with
`NoSpace` (`cache_equiv`, every scheduled Fuzz run since 2026-12-08).

## What Changes
- A start, once its new log has taken the old one's name, opens the
  directory the log lies in, syncs it and closes it, before the tier is
  ready; a step of that which fails turns the tier off, like any other
  step of a start.
- A rewrite, once the new log is the log, does the same; a step of that
  which fails leaves the log as it is, in place and true either way, and
  the next planned stop syncs the directory again. A planned stop waits
  for it, as it waits for the rest of a rewrite.
- The disk tier's plan holds a file for the log's directory whenever the
  tier keeps a log, not only when it saves at a planned stop.

## Impact
- Affected specs: cache-storage
- Affected code: `crates/longshore_s3_cache/src/store/` (`boot.rs`,
  `newlog.rs`, `logfile.rs`, `handover.rs`, `relog.rs`, `rewrite.rs`,
  `log.rs`, `tier.rs`, `drive.rs`, `sizes.rs`)
