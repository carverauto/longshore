## 1. Storage, in the simulator (`cache-storage`)
- [ ] 1.1 Crate `longshore_cache`, re-exported as `longshore::cache`; `CacheConfig::plan` and `Cache::new` beside `Net` and `Files` on one `Limits`; license headers, `docs/design.md` layout table
- [ ] 1.2 Path table and block table of fixed capacity, version numbers never reissued; property tests of the block arithmetic (blocks of a range, last block, no overflow)
- [ ] 1.3 Memory tier over `Extents` of the aligned class: take, hold, release, generations checked on every lookup
- [ ] 1.4 `Placement` trait and the CLOCK default; eviction in batches at insertion; the check at rest (index and tiers agree, no chunk leaks) run after every step of the tests
- [ ] 1.5 Disk tier over `Files`: striping, demotion batches as sequences, one direct read a block, promotion; every `DiskFaults` rate and placed fault run against it
- [ ] 1.6 The log: format with CRC-32C, append order, strict replay, boot identifier; `power_loss` and kills at every point of a batch
- [ ] 1.7 Counters; `alloc_guard::sealed` over hits, fills, demotions, promotions and evictions

## 2. Filling (`cache-filling`)
- [ ] 2.1 Claims: one fetch a block, waiters, failure answered to all
- [ ] 2.2 Fills through `S3::get` with `Expect` into the chunk; the checks before a block is entered; 412 and 404 handling; first sight of a path
- [ ] 2.3 The cap and its waiting room; the late race from the cache's own fill times
- [ ] 2.4 Simulated origin (the in-tree server) with stalls, resets, short bodies, wrong ranges and changed objects; trace hashes for every path

## 3. Serving (`cache-serving`)
- [ ] 3.1 Connections on armed accept and armed receive; request heads parsed in place; responses for GET, ranged GET and HEAD with conditions; pipelining in order
- [ ] 3.2 Hits by `Op::SendZc` from chunks, holds released at the last completion; disk hits; mixed responses in order; the bounds on slow clients
- [ ] 3.3 `sigv4`: verification beside signing, constant-time compare, the date window; the key and permission table and its reread; property tests against the signing side
- [ ] 3.4 Relayed PUT, DELETE, copy, multipart and listing; listed ETags kept; S3 error bodies
- [ ] 3.7 Bodies received into chunks and entered as the new version on the origin's acknowledgement; multipart parts of one block kept under their upload, bounded and timed out
- [ ] 3.5 TLS serving through `longshore_stream`; the build without `tls`
- [ ] 3.6 Fuzz targets: request heads and ranges; a misbehaving client

## 4. Consistency (`cache-consistency`)
- [ ] 4.1 Prefix modes and longest match; uncached relay for the rest
- [ ] 4.2 `through`: a write and its reads at the owner; forget or replace before answer; writes of unknown outcome; kept paths confirmed once after a restart; the notice of a direct write
- [ ] 4.3 `ttl` and `validate` with conditional requests on the cache's clock
- [ ] 4.4 Equivalence fuzz target: reads through the cache against the origin's history, with writes through and around it, evictions, restarts and faults, each mode held to its own promise
- [ ] 4.5 Exploration with the stateright explorer of a cache, two clients and an origin within stated bounds, with a deliberate bug that must be found (`scripts/test-explore.sh`)

## 5. Cluster and client (`cache-cluster`, `high-level-client`)
- [ ] 5.1 Rendezvous ownership over (node, core); membership from a list or from a DNS name resolved with `longshore_dns` on the cache's schedule; shards asked of each node; its version
- [ ] 5.2 Relay to the owner over TCP and over Unix-domain sockets; the membership request; 503 when the owner cannot be reached
- [ ] 5.3 `longshore-cached`: configuration, one pinned thread a core, shutdown within a bound, a failed shard leaving the others running
- [ ] 5.4 `longshore_s3::client`: shards on the builder, routing by owner, shards from a list or a name, the deadline and the fall back to the origin for reads and for writes, the bounded table of keys written directly and its notices; the model check of the new hand-offs
- [ ] 5.5 A simulated cluster of several nodes, clients, a resolver and one origin on `SimIo`, with partitions, nodes added and removed, and writes that fall back
- [ ] 5.6 A Kubernetes example in `deploy/`: a StatefulSet and its headless service, scaled up and down under load, the result recorded

## 6. On real kernels and a real store
- [ ] 6.1 `cache_uring` in `longshore-bench`: the checks on `UringIo` and `PosixIo` through `scripts/test-linux.sh`
- [ ] 6.2 DGX pair: hits from memory and from disk at 4 KiB, 64 KiB and 1 MiB (p50, p90, p99, p99.9), hits a second a core, CPU a GB, plain, over IPsec packet offload and over TLS; results in `bench/results/`
- [ ] 6.3 In-region AWS pair against Amazon S3: misses through the cache against the origin directly, the race's effect on the tail, a warm restart with the log, a run of hours with connections broken, and the hit ratio of an analytical workload read through it; results in `bench/results/`
- [ ] 6.4 Replace the model's assumed distributions in `openspec/notes/s3-cache/s3-cache-model.py` with the measured ones and record the table

## 7. Documentation and the gate
- [ ] 7.1 `docs/cache.md`: what it is and is not, the modes and what each cannot see, sizing, security, running it; `docs/limits.md`, `docs/status.md`, README
- [ ] 7.2 `cargo fmt`, clippy with `--all-features` and with `--no-default-features`, tests, model checks, explorations, license headers, `openspec validate --strict`
- [ ] 7.3 `openspec/project.md`: the twelfth crate, the program, and the cache's place in the testing strategy
