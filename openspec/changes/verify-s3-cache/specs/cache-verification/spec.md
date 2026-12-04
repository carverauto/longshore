## ADDED Requirements
### Requirement: Measured against Amazon S3
The cache SHALL be measured on machines in one AWS region against Amazon S3 before its latency model's S3 and AWS figures are taken as measured: misses through the cache against reads from the origin directly, the effect of racing a slow fetch on the tail, a warm restart with the log, a planned stop and start with the memory tier saved, a run of hours with connections broken, and the hit ratio of an analytical workload read through it. The results SHALL be recorded in `bench/results/`, and the model's assumed distributions replaced by the measured ones.

#### Scenario: Misses against the origin
- **WHEN** the same reads are made through the cache, each a miss, and from Amazon S3 directly
- **THEN** both are recorded at p50, p90, p99 and p99.9, so that what the cache adds to a miss is known

#### Scenario: A planned stop and start
- **WHEN** the cache is stopped with its memory tier saved and started again
- **THEN** the time to stop, the time to the first hit and the time until memory is restored are recorded

#### Scenario: The model measured
- **WHEN** the measurements are recorded
- **THEN** the latency model uses them in place of its assumed S3 and AWS distributions, and its table is recorded again
