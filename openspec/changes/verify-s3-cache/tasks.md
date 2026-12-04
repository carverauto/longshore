Moved from `add-s3-cache` on 2026-12-04 (the user): its tasks 6.3, the
S3 and AWS half of 6.4, and 7.5.

## 1. On Amazon S3
- [ ] 1.1 In-region AWS pair against Amazon S3: misses through the cache against the origin directly, the race's effect on the tail, a warm restart with the log, a planned stop and start with the memory tier saved (time to stop, time to the first hit, time until memory is restored), a run of hours with connections broken, and the hit ratio of an analytical workload read through it; results in `bench/results/`
- [ ] 1.2 Replace the model's assumed S3 and AWS distributions in `openspec/notes/s3-cache/s3-cache-model.py` with the measured ones and record the table in `openspec/notes/s3-cache/s3-cache-draft.md` (its fabric hits were measured in `add-s3-cache` 6.2)

## 2. The full mutation run
- [ ] 2.1 The full mutation run of `longshore_s3_cache` (`scripts/test-mutants.sh --full`, sharded over machines with `--shard K/N`): what survives or hangs fixed, or listed in `.cargo/mutants.toml` with the reason no test can tell it apart, then checked again on the changed lines and the survivors; the summary recorded
