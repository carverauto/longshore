# Status of the S3 cache

`longshore_s3_cache` is built by the OpenSpec change
[`add-s3-cache`](../../../openspec/changes/archive/2026-12-04-add-s3-cache/), whose
`tasks.md` records each group as it closed. This page says what is built
and tested, what was measured and where, and what is still open. How the
cache works is in [`cache.md`](cache.md), and its limits in
[`limits.md`](limits.md).

## In short

- Storage, filling, serving, the four consistency modes, the cluster, the
  program `longshore-cached` and the longshore client's routing are built
  and tested (groups 0 to 5).
- The cache runs on `io_uring` and on the portable backend on real kernels,
  and its hits were measured on a DGX Spark pair. A Kubernetes example was
  scaled and rolled under load.
- Not measured yet: the cache against Amazon S3. Not run yet: the full
  mutation run of the crate. Both moved to the change
  [`verify-s3-cache`](../../../openspec/changes/verify-s3-cache/).
- The crate is not published (`publish = false`) and not re-exported by
  the `longshore` facade until `verify-s3-cache` is done.

## What is built

| Group | What |
|---|---|
| 0 | The crate, `CacheConfig::plan` and `Cache::new` beside `Net` and `Files` on one `Limits`; the simulator rig; the exploration, loom and mutation targets |
| 1 | Storage: the path and block tables of fixed size; the memory tier over the aligned pool; the CLOCK policy behind a replaceable `Placement`; the disk tier over `Files` with direct I/O, striping and a CRC-32C a block; the log and its replay; counts and the board that reads them from another thread; the save at a planned stop, the restore after it in any boot; the log rewritten while the cache runs |
| 2 | Filling: claims, one fetch a block; fills through `S3::get` into the chunk, with `If-Match` and the checks before a block is entered; the cap, its waiting room, and the race of a slow fetch |
| 3 | Serving: GET and HEAD, whole, ranged and conditional, pipelined, from memory with zero-copy sends, from disk and from the origin; bounds on slow clients; SigV4 verification against the cache's key table, reread on its schedule; PUT, DELETE, copy, multipart and listing relayed, acknowledged bodies kept; TLS through `longshore_stream`, and a build without TLS |
| 4 | Consistency: modes a prefix, the longest deciding; `through`, where a write and the reads of its key meet; `ttl` and `validate` with confirmations on the cache's clock; the notice of a direct write |
| After 4 | Every header and object's describing headers kept whole; calls the cache has no name for sent on whole; bodies longer than a block relayed as they arrive; the settings table, file and environment |
| 5 | The cluster: rendezvous ownership over (node, core), membership from a list or a DNS name, relays over TCP and Unix-domain sockets; the program, with pinned cores, a stop that leaves first and saves, and a failed shard that leaves the others running; the client's routing, deadline, fallback and notices; a Kubernetes example |
| 6.1 | `cache_uring` in `longshore-bench`: the crate's self-check (`check::run_all`) on `UringIo` and `PosixIo` through `scripts/test-linux.sh` |

## How it is tested

The crate is built under four checks, each in place before the code it
checks. [`docs/testing.md`](../../../docs/testing.md#the-caches-four-checks)
says how to run each.

```sh
cargo test -p longshore_s3_cache              # simulation, units, the allocation guard
./scripts/test-explore.sh --mutants           # every exploration and each deliberate bug
./scripts/test-model.sh                       # the loom models
./scripts/test-mutants.sh                     # cargo-mutants over the lines a branch changed
```

- **Simulation.** Clients, the cache, its drives and the in-tree S3 server
  as the origin on `SimIo`, with network faults (resets, short sends,
  partial receives, delays, refused connects, partitions), drive faults
  (torn, lost and misdirected writes, read errors, flipped bits), kills
  and power losses at every tick of a run, of a stop and of the start after
  it, and an origin told to stall, reset, cut bodies short and answer with
  other ranges while its objects change. The cache's books are checked
  after every step, and nothing is allocated after build. A simulated
  cluster of four nodes, a resolver, an origin and routing clients covers
  nodes added and removed and clients cut off from owners.
- **Equivalence.** Every read through the cache is checked against the
  origin's history for a version its prefix's mode allows, with writes
  through and around the cache, evictions, restarts and faults: seeded in
  the suite and as the fuzz target `cache_equiv`.
- **Transparency.** Each call of S3's object API, with every header S3
  takes, sent to the origin directly and through the cache, under each
  mode, on a miss and on hits from memory and disk; the answers held line
  for line and byte for byte (`tests/transparent`).
- **Explorations** with `ultrastate_sweep` of the real code, every order of
  completions within small bounds: serving two clients; the store's tiers
  and log across kills; planned stops across kills and power losses; the
  log rewritten; the fills against an origin that stalls and resets while
  an object changes; eviction against a send in flight, a client hanging
  up, refusals that reveal nothing; each consistency mode with writes
  through and around the cache; two nodes whose maps change around a
  relayed request. Each has a deliberate bug that must be found:
  `cache_short_send_starts_over`, `cache_stale_write_believed`,
  `cache_log_before_write`, `cache_start_dir_not_synced`,
  `cache_fill_without_if_match`, `cache_hold_released_early`,
  `cache_write_not_forgotten`, `cache_hop_unmarked`. They run on macOS and
  in the Linux container.
- **Loom models** of what a second thread reaches: the stop
  (`Stopper`), the counts a shard posts on a board, and the cluster's map
  shared by a node's shards and a client's threads
  (`longshore_s3`'s `client_model`).
- **Fuzz targets:** `cache_request`, `cache_range`, `cache_client` and
  `cache_equiv` in `fuzz/`.
- **Real kernels.** `cache_uring` runs the self-check on `io_uring` and the
  portable backend. The program's own tests run nodes on the kernel's
  sockets: two cores serving every key on every port, a stop that saves and
  a start that serves every saved block with the origin gone, two nodes of
  which one leaves, a node on `io_uring` on Linux, and the longshore client
  routing to a node of two cores.

### Mutation runs

| Run | Mutants | Result |
|---|---|---|
| Group 0, 2026-11-30 | 273 | 228 caught, 45 that do not build, none surviving, none hung |
| Group 1, 2026-12-01 | 1,801 | 1,496 caught, 179 that do not build, 100 surviving and 26 hung; each answered with a test or a change, none with an exclusion; re-checked on the changed lines and the survivors until none was left |
| Groups 2 to 5 | | not run, at the user's choice; the whole crate is now 6,424 mutants, about 80 s each on one machine |

The full run of the crate is task 2.1 of
[`verify-s3-cache`](../../../openspec/changes/verify-s3-cache/), sharded
over machines.

## Measured

### Hits on a DGX Spark pair

[`cache-dgx-spark-pair-hits.md`](../../../bench/results/cache-dgx-spark-pair-hits.md),
2026-12-03: Linux 7.0 on AArch64, over a 200 GbE link with MTU 9000. One
cache shard on `io_uring` pinned to one core, its disk tier on NVMe with
direct I/O, blocks of 64 KiB; the origin the in-tree S3 server on the
other host; one load thread on the other host with 16 connections, each
asking for the next key as soon as its answer is whole; 10 s measured
after a warming pass.

Hits from memory:

| Size | Hits/s | GB/s | Cache core busy | p50 | p99 | p99.9 |
|---|---|---|---|---|---|---|
| 4 KiB | 92,728 | 0.38 | 96% | 168 µs | 352 µs | 442 µs |
| 64 KiB | 50,136 | 3.29 | 80% | 295 µs | 705 µs | 1.03 ms |
| 1 MiB | 5,293 | 5.55 | 25% | 2.88 ms | 4.98 ms | 5.51 ms |

At 1 MiB the one load thread is the limit, not the cache.

Hits mostly from disk, with sets larger than memory (384 chunks in
memory, 16,384 on disk):

| Size | Hits/s | GB/s | Cache core busy | p50 | p99 | p99.9 |
|---|---|---|---|---|---|---|
| 4 KiB | 48,292 | 0.20 | 80% | 311 µs | 754 µs | 1.05 ms |
| 64 KiB | 31,943 | 2.09 | 76% | 492 µs | 803 µs | 1.47 ms |
| 1 MiB | 4,548 | 4.77 | 56% | 3.15 ms | 6.42 ms | 8.65 ms |

Plain HTTP, TLS 1.3 served by the cache, and plain HTTP over IPsec with
packet offload on both cards, all hits from memory:

| Size | Plain | TLS | IPsec |
|---|---|---|---|
| 4 KiB | 94,271 hits/s, p50 164 µs | 89,256 hits/s, p50 176 µs | 40,001 hits/s, p50 336 µs |
| 64 KiB | 3.68 GB/s, cache core 90% | 2.38 GB/s, cache core 91% | 1.96 GB/s, cache core 50% |
| 1 MiB | 5.53 GB/s, cache core 25% | 3.20 GB/s, cache core 71% | 5.44 GB/s, cache core 31% |

With 64 connections, 4 KiB hits from memory reached 141,539 a second in
the clear (the load thread then the limit) and 83,555 over IPsec. The
file has the p90 and the percentiles of every run, the load thread's
share, and where each hit came from.

### Kubernetes

[`cache-k8s-orbstack.md`](../../../bench/results/cache-k8s-orbstack.md),
2026-12-02: [`deploy/cache/`](../../../deploy/cache/) on OrbStack's
Kubernetes (one arm64 node, Linux 7.2), pods of two cores on `io_uring`,
a RustFS origin, four readers.

- Scaled 3, 5, 2 and 3 pods under load: 191,381 whole reads in 181 s,
  none failed.
- Two rolling updates with `store.save` on: 159,246 whole reads in 152 s,
  none failed. A stop took 8.19 to 8.23 s (the leave of 8 s, then the save
  of 94 to 114 blocks a core in under 230 ms); a start served after 35 to
  70 ms, with every saved block back and nothing fetched again.

### The latency model

The design's latency model
(`openspec/notes/s3-cache/s3-cache-model.py`) now uses the measured hits
on the fabric. Its Amazon S3 and AWS figures are still assumptions.

## Still open

`add-s3-cache` is complete and archived. Moved from it to [`verify-s3-cache`](../../../openspec/changes/verify-s3-cache/),
since the machine it was built on has no AWS access and the run is too
long for one machine:

- 1.1: an in-region AWS pair against Amazon S3: misses through the cache
  against the origin directly, the race's effect on the tail, a warm
  restart with the log, a planned stop and start with the memory tier
  saved, a run of hours with connections broken, and the hit ratio of an
  analytical workload read through it.
- 1.2: the latency model given the measured S3 and AWS distributions.
- 2.1: the full mutation run of the crate.

Known gaps in what is built:

- No relay between nodes of a cache that serves TLS: such a request is
  answered 503. How those relays are protected (TLS on the relay, or a
  network already protected below it) is undecided.
- No exploration of TLS serving; it is covered by simulation tests
  (`tests/tls`).
- The defaults for fills, their room and races, the answer window and the
  bounds are not measured. CLOCK is the default policy; S3-FIFO is to be
  measured against it before the default is called settled.
- The items under "What it does not do" in [`limits.md`](limits.md).

## Later

Not in this change, with the reasons in the design: objects below a block
packed into chunks; blocks sealed once at fill for end-to-end encryption;
one origin response received into several chunks, so a block can be sent
on before it is whole; a second owner for hot keys; Google Cloud Storage
as an origin; presigned URLs and `aws-chunked` bodies; invalidation from
the origin's event notifications.
