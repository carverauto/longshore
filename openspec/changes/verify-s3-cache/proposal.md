# Change: Verify the S3 cache on Amazon S3 and by a full mutation run

## Why
`add-s3-cache` built and tested the cache, measured it on a DGX Spark pair,
and closed. Three checks it planned could not be made where it was built:
there is no AWS account to measure the cache against Amazon S3, so the
latency model's S3 and AWS figures are still assumptions; and the full
mutation run of the crate, 6,424 mutants at about 80 s each, is too long for
one machine at a group's end. The user moved them here on 2026-12-04, to be
done by whoever has the access and the machines.

## What Changes
- An in-region AWS pair against Amazon S3: misses through the cache
  against the origin directly, the race's effect on the tail, a warm
  restart with the log, a planned stop and start with the memory tier
  saved, a run of hours with connections broken, and the hit ratio of an
  analytical workload read through it; results in `bench/results/`.
- The latency model (`openspec/notes/s3-cache/s3-cache-model.py`) given
  the measured S3 and AWS distributions, its table recorded; its fabric
  hits are measured already (`add-s3-cache` task 6.4, from 6.2).
- The full mutation run of `longshore_s3_cache`, every survivor or hang
  fixed or listed with its reason, and its summary recorded.

## Impact
- Affected specs: `cache-verification` (one requirement added: measured
  against Amazon S3). The full mutation run is required already by
  `cache-verification`'s "Mutation tested with cargo-mutants".
- Affected code: none planned; the mutation run may add tests or fix what
  a surviving mutant shows.
- Needs an AWS account and machines in one region, and machine time for
  the mutation run (it shards: `scripts/test-mutants.sh --shard K/N`).
