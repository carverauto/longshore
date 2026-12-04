# Change: An S3 cache for read-heavy workloads, on the shared I/O backend

## Why
A read of S3 in region takes about 25 ms at the median and 100 ms at the
p99, and analytics reads the same immutable files from many processes and
nodes. The same request and response between two hosts on the fabric takes
20 µs on longshore's ring (milestone 30). A cache in the readers' cluster,
built from the parts longshore already has (one ring per core, registered
memory sent zero-copy, direct file I/O, the S3 store for the misses), turns
a repeated read into that round trip. The evaluation, what T4 teaches and
the latency model are in `openspec/notes/s3-cache/s3-cache-draft.md`.

## What Changes
- A new crate, `longshore_s3_cache` (not published, and not re-exported by
  `longshore`, until the change is done): a
  `Cache` set written against the `Io` trait, planned and driven as `Net`
  and `Files` are, so that it shares one backend and one thread with them
  and with the store. It holds the tiers, the index, the fills and the
  serving of requests, and does no I/O itself.
- A program, `longshore-cached`, a binary of that crate: one thread a core, each with one
  backend, one `Cache`, one store an origin, sharing nothing.
- **Storage** (`cache-storage`): objects cached as aligned blocks of a
  fixed size in chunks of the same size, in a memory tier that is the
  registered aligned pool and a disk tier of direct-I/O files; exclusive
  tiers; a fixed index; hold counts with generations; eviction at
  insertion by a replaceable policy; a log that keeps the disk tier across
  a restart of the process; and, when set to, the memory tier saved at a
  planned stop and restored at the next start, so that a rolling update
  costs a node no warmth.
- **Filling** (`cache-filling`): a block the cache does not hold is fetched
  once whoever asks, with `If-Match` on the version the cache knows,
  straight into the chunk it will be served from; a slow fetch is raced
  once; fetches in flight are capped.
- **Serving** (`cache-serving`): an S3 endpoint over HTTP/1.1 for GET
  (whole and ranged), HEAD, and listing, PUT, DELETE and multipart relayed
  to the origin, the body stored kept as the cached object; requests
  verified with SigV4 against the cache's own keys and permissions; a hit
  sent zero-copy from the chunk.
- **Consistency** (`cache-consistency`): one stated mode a prefix
  (`immutable`, `through`, `ttl`, `validate`), so that what a hit promises
  is configured, never implied.
- **Cluster** (`cache-cluster`): each key owned by one shard (a core of a
  node) by rendezvous hashing; a request reaching another shard is relayed
  to the owner; membership from a list or from a DNS name such as a
  Kubernetes headless service, so that an orchestrator can scale it.
- **The client** (`high-level-client`): a client given cache shards sends
  each read and write to the shard that owns its key and goes to the
  origin itself when the cache does not answer in time.
- **Verification** (`cache-verification`, `model-checking`): built from the
  first commit under four checks, each in place before the code it
  checks: the simulator with faults, stateright explorations of the real
  code with a deliberate bug each, loom models of everything a second
  thread can reach, and mutation testing with `cargo-mutants`.
- Not in this change: objects packed below a block, sealing blocks at fill
  for end-to-end encryption, relaying bytes before a block is whole,
  replicas of hot keys, Google Cloud Storage as an origin. `design.md`
  says why each waits.

## Impact
- Affected specs: new `cache-storage`, `cache-filling`, `cache-serving`,
  `cache-consistency`, `cache-cluster`, `cache-verification`;
  `high-level-client` and `model-checking` (one requirement added each).
- Affected code: new `crates/longshore_s3_cache`, its program a binary of it;
  `longshore_s3::sigv4` (verification beside signing); `longshore_s3::client`
  (routing and fallback); `longshore` (re-export); `longshore-bench`
  (`cache_uring`); `fuzz/` (cache equivalence); `scripts/test-mutants.sh`,
  `scripts/test-explore.sh`, `scripts/test-model.sh`, `.cargo/mutants.toml`,
  CI; the cache's documentation in `crates/longshore_s3_cache/docs/`,
  `docs/testing.md`.
- First principles: each shard is one thread on one completion queue with
  no lock (1); every table, chunk and slot is made at build (2); a hit and
  a fill copy no body (3); verification signs the head only and no body is
  hashed (4); the crate is written against `Io` and runs whole in the
  simulator (5); validity periods, race delays and membership refresh are
  the cache's own (6); no new dependency on the data path (7).
- The target is analytics that reads far more than it writes: reads are
  served from the cache, and writes through it fill it as misses do, so
  `immutable` and `through` are the modes the documentation leads with.
