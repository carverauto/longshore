Every group below adds its code together with its simulation tests, its
exploration and deliberate bug, its loom model where a second thread can
reach what it adds, and a clean full mutation run; a group is not closed
while any of the four fails (`cache-verification`).

The full mutation run is made once a group, when its last task is done
(the user, 2026-11-30: a run after each task takes too long), and what it
finds is fixed before the group is closed. What is fixed is checked again
with the mutants on the changed lines and the ones that survived or
hung, not with another full run (the user, 2026-12-01). Until then a task is done when
its tests, lints and the other checks pass.

## 0. The four checks, before the code (`cache-verification`, `model-checking`)
- [x] 0.1 Crate `longshore_s3_cache` (not published, not in `longshore` until done), with `CacheConfig::plan` and `Cache::new` beside `Net` and `Files` on one `Limits`, and nothing else; `Cache` checked at compile time to be neither `Send` nor `Sync`; license headers, `docs/design.md` layout table
- [x] 0.2 Simulator rig: a `Cache`, its `Files`, a simulated origin (the in-tree server) with the store that reaches it, and hand-driven clients on one `SimIo` (a resolver joins with the first name resolved, 5.1); seeds, trace hashes, the check at rest called after every step, `alloc_guard::sealed`
- [x] 0.3 Exploration target for the cache in `scripts/test-explore.sh`: digest, bounds, the first property (every request ends exactly once) and its deliberate bug under `--cfg longshore_mutant`; run on macOS and in the Linux container
- [x] 0.4 Loom target for the cache in `scripts/test-model.sh`, on `longshore_mailbox`'s `sync` shim, with the sequential-specification check of histories
- [x] 0.5 `scripts/test-mutants.sh` over `cargo-mutants` (27.1, installed locally): `--in-diff` against the base for a pull request's changed lines, `--full` for a whole crate, `--jobs N` to run several mutants at once; `.cargo/mutants.toml` with what is mutated, the time limit and the exclusions (one pattern each, a reason in a comment, none to start with); `mutants.out*/` in `.gitignore`; a survivor or a timeout fails the script

Group 0 as closed on 2026-11-30: 87 tests on macOS and in the Linux
container; explorations of 1,129, 27,769 and 160,385 states, the same on
both, and the deliberate bug found; three loom models; the full mutation
run (cargo-mutants 27.1.0) of 273 mutants, 228 caught, 45 that do not
build, none surviving, none hung, with no exclusion listed. The task that
continuous integration runs all four was 0.6 and is 7.4, the last (the
user, 2026-11-30): the workflow is written and has not been pushed, and
it is done when it has run once on a runner.

## 1. Storage, in the simulator (`cache-storage`)
- [x] 1.2 Path table and block table of fixed capacity, version numbers never reissued; property tests of the block arithmetic (blocks of a range, last block, no overflow)
- [x] 1.3 Memory tier over `Extents` of the aligned class: take, hold, release, generations checked on every lookup
- [x] 1.4 `Placement` trait and the CLOCK default; eviction in batches at insertion; the check at rest (index and tiers agree, no chunk leaks) run after every step of the tests

Tasks 1.2 to 1.4 as done on 2026-11-30: `longshore_s3_cache::store`, 157 tests
in the crate on macOS and in the Linux container; the full mutation run of
613 mutants, 538 caught, 75 that do not build, none surviving, none hung,
with no exclusion listed. Its first run left 22 survivors and 9 hangs, and
one of them was a fault: a block number past the highest named a block of
the next version (`design.md`, "A probe ends whatever the table holds").

- [x] 1.5 Disk tier over `Files`: striping, demotions as single writes with a bound in flight, one direct read a block checked against its CRC-32C, promotion; every `DiskFaults` rate and placed fault run against it

Task 1.5 as done on 2026-11-30: 223 tests in the crate on macOS and in the
Linux container, the disk tier's among them on the simulated drives under
every fault they have, and the allocation guard over demotions, reads and
promotions. A full mutation run of 874 mutants caught 784, 89 do not
build, none hung, and one survived (a field written twice in
`Disk::take`); the field is gone and a test pins what it set, and that
fix has not been run against the mutants again: the user stopped the
mutation runs for this group.

- [x] 1.6 The log: format with CRC-32C, append order, strict replay, boot identifier; `power_loss` and kills at every point of a batch

Task 1.6 as done on 2026-11-30: 272 tests in the crate. The process is
killed at every tick of a run that fills, evicts, promotes and changes
what the tier keeps, at every tick of the start that follows, and of a
first start; each operation of a start and each append is failed in
turn; logs of another boot, shape or set of files, with a bit changed,
cut in a record, and longer than a block are each taken back or not as
they should be. No mutation run: one is made for the group at its end,
if the user asks for it.

- [x] 1.7 Counters; `alloc_guard::sealed` over hits, fills, demotions, promotions and evictions

Task 1.7 as done on 2026-11-30: `Store::counts`, eighteen counts, each
pinned by a test to the one thing it is of; the allocation guard's test
of a store with a disk tier and a log now says that hits in memory and
on disk, fills, demotions, promotions, evictions, changed objects and
appends each happened at least ten times under the seal. 285 tests. No
mutation run.

- [x] 1.8 Exploration of the tiers and index (fill, hit, demote, promote, evict, kill and replay) with its deliberate bugs (a generation not checked, a log record before its write); loom model of counters read from another thread

Task 1.8 as done on 2026-11-30: the store explored in 585 states with no
kill, 9,410 with one kill, 42,747 with two, and 24,167 with one kill and
an operation held back, the same on macOS and in the Linux container,
every invariant kept and every case reached; the
two deliberate bugs found, each by the property it breaks; `board`, the
counts for another thread, with two loom models, which fail when the
board is broken on purpose. 290 tests. No mutation run.

- [x] 1.9 The reserve: with the save setting on, blocks in memory and on disk together never exceed the disk tier's chunks; the plan's refusal of a disk tier smaller than the memory tier

Task 1.9 as done on 2026-11-30: `StoreSizes::with_save`, the plan's two
refusals, and the rule kept where a block is added and checked at rest.
298 tests. No mutation run.

- [x] 1.10 The save at a planned stop: the policy's order, batches and log records marked as saved from memory with their rank, the time bound, fills in flight; then the sync and the synced mark

Task 1.10 as done on 2026-11-30: `Store::save` and `end_save`, the
policy's `memory_to_save`, `Saved` entries with their rank and the mark
in the log, the syncs of files and directories. A stop is killed at
every tick and each of its operations failed in turn; after a power loss
the files, their names and every saved block are there, and without a
stop they are not. The allocation guard holds over a stop. 312 tests. No
mutation run.

- [x] 1.11 The restore: the mark retracted with a sync before any chunk is written, saved blocks served as disk hits at once, promoted on a hit and by a background pass in saved order below every request; format versions, and a cold start on one not read

Task 1.11 as done on 2026-11-30: a marked log is taken back after a
reboot and its mark written over and synced first; a cold start syncs
its claim; the store reads the saved blocks back itself, in the stop's
order, behind every request; a stop that begins ends the order of the
one before (a `Saving` entry). Power is lost at every tick of the start
after a stop and each of its operations failed in turn: the start after
it finds every saved block or none. That found a store that never came
to rest once its tier was off with entries still owed to the log. The
allocation guard holds over such a start. 328 tests. No mutation run.

- [x] 1.12 Simulation of stops and starts with `power_loss`, kills and disk faults at every point of a save, of the mark and of its retraction, across a reboot and within one boot; their exploration and its deliberate bug (a mark not retracted before a chunk is written again)

Task 1.12 as done on 2026-11-30: sweeps over every point of a stop and
of the start after it (power lost, killed, an operation failed; across
a reboot and within one boot), a campaign of lives ended six ways on
drives that work and drives that fail, and an exploration of a stop,
the start after it and the chunks written again, with kills and power
losses anywhere; its deliberate bug, `cache_mark_not_retracted`, is
found. They found four defects, all fixed with a test each: a stop with
nothing in memory and a full disk tier never ended; a log that named an
object again in another slot was refused whole; a tier that went off
while it wrote its new log renamed it, unfinished, over the old; and a
start killed between the retraction and its own log, after a reboot,
left the next start cold. For the last the record written over a mark
now names its boot. 337 tests. No mutation run.

- [x] 1.13 The log rewritten while the cache runs (the user, 2026-11-30): past a bound on its length the tier writes a new log under the temporary name, holding what it keeps, from a cursor over the chunk table and a bounded amount a poll, while entries go on being appended to the old log and, for chunks the cursor has passed, to the new; renamed over the old when whole; reads and demotions never wait for it; kills at every point of it, and a rewrite that fails leaves the old log in use; full mutation run clean

Task 1.13 as done on 2026-12-01: past its bound the log is rewritten
beside the one in use, from a cursor over the chunk table and what is
said meanwhile of the chunks it has passed; when the two say the same
every record goes to both, and the new one is renamed over the old. A
store that rewrites its log does the same work tick for tick as one that
does not; kills at every tick, every operation failed in turn under
load, a stop begun at every tick, each with the base written in one
poll and with a chunk a poll; the campaign of lives, the allocation
guard, and an exploration with a kill anywhere. 387 tests.

Group 1 as closed on 2026-12-01. The full mutation run (cargo-mutants
27.1.0): 1,801 mutants in 49 minutes, 1,496 caught, 179 that do not
build, 100 surviving and 26 hung. Each was answered with a test or a
change, none with an exclusion; what they showed is in the design notes
of task 1.13. The re-checks were of the mutants on the lines changed
since the run and of the survivors and hangs only (the user, 2026-12-01:
no second full run to confirm), about 250 mutants a pass: 7 and 4 left
after the first, 1 after the second, none after the third. Explorations
and their four deliberate bugs, the loom models and the tests pass on
macOS and in the Linux container.

## 2. Filling (`cache-filling`)
- [x] 2.1 Claims: one fetch a block, waiters, failure answered to all

Task 2.1 as done on 2026-12-01: `fill::Claims`, a table of fixed size
that does no I/O. The first request for a block is told to fetch, the
rest wait; each is answered once, in the order it came, with how the
fetch ended, and the next request after a fetch has ended fetches anew.
A request that goes away leaves, and the fetch goes on. 407 tests: the
behaviour, a property test against a model, the table's own check shown
each kind of broken books, and the allocation guard. No mutation run.

- [x] 2.2 Fills through `S3::get` with `Expect` into the chunk; the checks before a block is entered; 412 and 404 handling; first sight of a path

Task 2.2 as done on 2026-12-01: `fill::Fills`, the fetches in flight, a
table of fixed size beside the claims. A block is one GET through the
origin's store, of exactly its bytes and with `If-Match` on its
version's ETag, into a memory chunk taken from the cache's store, and is
entered only when the answer is that block (`fill/judge.rs`: the status,
the range, the length, the ETag, the checksum where one came); a block
that is the whole object is asked for without a range, so that its
CRC-64/NVME comes with it. The first sight of a path is one HEAD however
many requests name it (a claim with no key: `Claims::open` and `join`).
A 412, an answer of another ETag or a 404 makes the cache forget the
path, if it still knows it at the fetch's version. `S3::buffer_size` was
added to `longshore_s3`: the store is told no length of the chunk it
receives into, so a fetch through one that takes more than a block is
refused. 517 tests: the judge on answers of every kind, the fetches
against the in-tree origin on the simulator through the real S3 store
(`tests/common/origin.rs`), every refusal, the tables' own checks shown
each kind of broken books, and the allocation guard, with and without
network faults. No mutation run.

- [x] 2.3 The cap and its waiting room; the late race from the cache's own fill times

Task 2.3 as done on 2026-12-01: a fetch is a place in the fills' table
with up to two requests to its origin. As many are in flight as the
fills are planned for (`FillSizes::new`); one more waits its turn in a
bounded room (`with_room`), in the order it came, and is started by
`Fills::poll`; past the room a request is refused. A block that has run
for the p90 of the cache's latest 64 fetches, or half a second until 64
were measured, is asked a second time into a second chunk
(`with_races`), beside the bound and within one of its own: the first of
the two to end well is the block, and the other runs to its end with
nobody waiting. `Fills::race_due_ns` says when to poll at the latest.
The origins' stores are handed over as a slice, a path's origin naming
its store, so that what waits is started through its own. 560 tests:
bursts at the bound and through the room, requests that hang and
requests that are merely slow, two origins on one backend
(`World::with_origins`), the table's check shown each kind of broken
books, the delay from times of every shape, and the allocation guard
with fetches that wait and that race. No mutation run.

- [x] 2.4 Simulated origin (the in-tree server) with stalls, resets, short bodies, wrong ranges and changed objects; trace hashes for every path

Task 2.4 as done on 2026-12-01: the in-tree server, the origin of every
test of the fills, learned what a fetch of a range still had to be shown:
a body cut short (`TruncateBody`, which a range ignored before), a valid
answer of half the range (`HalfRange`), and the whole object for a range
(`IgnoreRange`); its own crate's tests and the S3 store's pass with it.
A campaign by seed (`tests/fill/campaign.rs`) sends requests in bursts
while the origin is told at random to misbehave and its objects are
stored anew and erased, on a quiet network and on one with faults: each
request that stays is answered once, every block the store holds is the
object its version names, the books agree after every call, and nothing
is left in flight or held. Each path of a fill replays to its trace hash
(`tests/fill/paths.rs`), on a quiet network and with faults. Bit flips
are left out of these networks: a range carries no checksum, which the
design now says. 564 tests. No mutation run.

- [x] 2.5 Exploration of fills (claims, the race, the cap, a changed object during a multi-block read) with its deliberate bug (a fill without `If-Match`); full mutation run clean

Task 2.5 as done on 2026-12-01: the fills explored on the cache's store,
the S3 store and the in-tree origin, every choice the chooser's
(`tests/explore/fills.rs`). Two scenarios, as small as their properties
need: the object changed underneath while its two blocks are fetched one
at a time with room for one more, with up to two departures from the
first order of completions (100,120 states) and with a reset anywhere
(24,723); and a fetch stalled and raced, completions in their first
order (59 states), since at each step of a stall the simulator picks
where to look first though nothing completes, and a departure there
changes nothing. A block entered is its version's bytes, each request
that stays is answered once, the books agree, and nothing is held at the
end. The deliberate bug `cache_fill_without_if_match` (no precondition,
and the answer's ETag not compared) is found in 6,163 states. The fills'
digest (`fill/digest.rs`) leaves out what only records history; the
origin gained `Server::store_object`. A review of the fill code found no
defect that serves a wrong byte; a 404 for a version the cache has left
now starts its requests over, as the spec says.

Group 2's full mutation run was not made: the user chose to skip it on
2026-12-01 and go on to group 3.


## 3. Serving (`cache-serving`)
- [x] 3.1 Connections on armed accept and armed receive; request heads parsed in place; responses for GET, ranged GET and HEAD with conditions; pipelining in order
- [x] 3.2 Hits by `Op::SendZc` from chunks, holds released at the last completion; disk hits; mixed responses in order; the bounds on slow clients
- [x] 3.3 `sigv4`: verification beside signing, constant-time compare, the date window; the key and permission table and its reread; property tests against the signing side
- [x] 3.4 Relayed PUT, DELETE, copy, multipart and listing; listed ETags kept; S3 error bodies
- [x] 3.7 Bodies received into chunks and entered as the new version on the origin's acknowledgement; multipart parts of one block kept under their upload, bounded and timed out
- [x] 3.5 TLS serving through `longshore_stream`; the build without `tls`
- [x] 3.6 Fuzz targets: request heads and ranges; a misbehaving client
- [x] 3.8 Exploration of serving (eviction against a send in flight, a client closing mid-response, refusals revealing nothing) with its deliberate bug; full mutation run clean, the signature comparison and the prefix check among the mutants caught


Group 3 as done on 2026-12-01, by agents working at once on separate
files: a cache that owns its store, fills and origins and serves GET and
HEAD (whole, ranges, conditions, pipelined) from memory by `SendZc` from
the chunk, from disk through one direct read, and from the origin through
the fills, with bounds on slow clients (3.1, 3.2); every request verified
against the cache's own key table, reread on its schedule, by SigV4
recomputed and compared in constant time (3.3); PUT, DELETE, copy,
multipart and listing relayed with the origin's own answers, an
acknowledged body kept as the new version's block in the chunk it was
received into, multipart parts in whole blocks kept under their upload,
listings remembered (3.4, 3.7); TLS through `longshore_stream`, the one
copy being the seal, and a build without `tls` that refuses a TLS setting
(3.5); fuzz targets of heads, ranges and a misbehaving client (3.6); and
three explorations of serving with the deliberate bug
`cache_hold_released_early` (3.8). Group 3's full mutation run was not
made: the user asked to go on without mutation runs. As built notes are
in the design under "### Serving".

## 4. Consistency (`cache-consistency`)
- [x] 4.1 Prefix modes and longest match; uncached relay for the rest
- [x] 4.2 `through`: a write and its reads at the owner; forget or replace before answer; writes of unknown outcome; kept paths confirmed once after a restart; the notice of a direct write
- [x] 4.3 `ttl` and `validate` with conditional requests on the cache's clock
- [x] 4.4 Equivalence fuzz target: reads through the cache against the origin's history, with writes through and around it, evictions, restarts and faults, each mode held to its own promise
- [x] 4.5 Exploration of each mode with writes through and around the cache, two clients and an origin, with its deliberate bug (a path not forgotten before a write is answered); full mutation run clean


Group 4 as done on 2026-12-01: prefix modes by the longest prefix, with
keys under no rule relayed uncached (4.1); `through`, where a write and
the reads of its key meet in one place, the path forgotten or replaced
before any write is answered, a read meeting a write in flight relayed
uncached, a first sight in flight spoiled when a write lands, paths kept
from an earlier run confirmed once, and the notice of a direct write
(4.2); `ttl` and `validate` confirming with one HEAD a path on the
cache's clock, stamped at the time it was sent (4.3); an equivalence
check of every read against the origin's history under each mode, with
writes through and around the cache, evictions, real restarts and
faults, seeded in the suite and as a fuzz target (4.4); and an
exploration of each mode with the deliberate bug
`cache_write_not_forgotten` (4.5). The checks found four defects, all
fixed with tests: a read under `validate` that joined a confirmation sent
before the object changed was served the old version (a request now joins
a question already sent only if its mode accepts an answer stamped then);
a confirmation was stamped when its answer came, stretching `ttl` by a
round trip; the cache's books flagged a slot that rightly waited for its
call at the origin; and a request short of a memory chunk for a moment
was answered 503 (it now waits, within the answer's bound). No mutation
run, at the user's choice. As-built notes are in the design under
"### Consistency".

## 5. Cluster and client (`cache-cluster`, `high-level-client`)
- [x] 5.1 Rendezvous ownership over (node, core); membership from a list or from a DNS name resolved with `longshore_dns` on the cache's schedule; shards asked of each node; its version
- [x] 5.2 Relay to the owner over TCP and over Unix-domain sockets; the membership request; 503 when the owner cannot be reached
- [x] 5.3 `longshore-cached`: configuration, one pinned thread a core, shutdown within a bound with the memory tier saved when set to and the node announced as leaving first, a failed shard leaving the others running
- [x] 5.4 `longshore_s3::client`: shards on the builder, routing by owner, shards from a list or a name, the deadline and the fall back to the origin for reads and for writes, the bounded table of keys written directly and its notices; the model check of the new hand-offs
- [x] 5.5 A simulated cluster of several nodes, clients, a resolver and one origin on `SimIo`, with partitions, nodes added and removed, and writes that fall back
- [x] 5.6 A Kubernetes example in `deploy/`: a StatefulSet and its headless service, scaled up and down under load, the result recorded
- [x] 5.7 Exploration of two nodes with a membership change and a relayed request, with its deliberate bug; loom models of the membership shared by a node's shards, of shutdown, and of the client's shard map, fallback and table of keys written directly (the full mutation run moved to 7.5, the user, 2026-12-03). Closed 2026-12-03: the two nodes explored with their maps changing and the request relayed at most once, `cache_hop_unmarked` found, on macOS and in the Linux container; one loom model of the map (`longshore_s3::membership`), which a node's shards and a client's lanes share alike; one of the stop (`Stopper`); and the board a shard posts its counts on. The client's fallback and its table of keys written directly live on its worker's own thread (its route shares only the map), so no second thread reaches them and there is nothing more to model
- [x] 5.8 A rolling update of the Kubernetes example with the save setting on: a grace period above the save's bound, volumes that outlast a pod, each node back warm; the times of the save and the restore recorded

## 6. On real kernels and a real store
- [x] 6.1 `cache_uring` in `longshore-bench`: the checks on `UringIo` and `PosixIo` through `scripts/test-linux.sh`
- [x] 6.2 DGX pair: hits from memory and from disk at 4 KiB, 64 KiB and 1 MiB (p50, p90, p99, p99.9), hits a second a core, CPU a GB, plain, over IPsec packet offload and over TLS; results in `bench/results/`
- [x] 6.3 Moved to `verify-s3-cache` 1.1 (the user, 2026-12-04): this system has no AWS access. In-region AWS pair against Amazon S3: misses through the cache against the origin directly, the race's effect on the tail, a warm restart with the log, a planned stop and start with the memory tier saved, a run of hours with connections broken, and the hit ratio of an analytical workload read through it
- [x] 6.4 Replace the model's assumed distributions in `openspec/notes/s3-cache/s3-cache-model.py` with the measured ones and record the table: the fabric's hits measured (from 6.2, 2026-12-03) and the table recorded; S3's and the AWS hits moved to `verify-s3-cache` 1.2 (the user, 2026-12-04)

## 7. Documentation and the gate
- [x] 7.1 The cache's documentation in `crates/longshore_s3_cache/docs/` (the user, 2026-12-03), not the workspace's `docs/`: what it is and is not, the modes and what each cannot see, sizing, security, running it; its limits and status; and the README. Closed 2026-12-04: `cache.md` (what it is and is not, the modes and what each cannot see, sizing, security, running it and its settings), `limits.md`, `status.md`, and the README pointing to them
- [x] 7.2 `cargo fmt`, clippy with `--all-features` and with `--no-default-features`, tests, model checks, explorations with their mutants, license headers, `openspec validate --strict` (the full mutation run is `verify-s3-cache` 2.1). Closed 2026-12-04 in the Linux container: fmt, clippy (all features, no default features, `ring`, `rustls`, the explored build), the tests with and without TLS, the loom models, every exploration with its deliberate bug; license headers and `openspec validate --strict` on the Mac
- [x] 7.3 `openspec/project.md`: the cache crate and its program, and the cache's place in the testing strategy
- [x] 7.4 Continuous integration runs all four on every pull request, `cargo-mutants` installed there at a pinned version and run on the changed lines; `docs/testing.md` says how to run each and how to read a surviving or hanging mutant; `openspec/project.md`'s testing strategy names the mutation run
- [x] 7.5 Moved to `verify-s3-cache` 2.1 (the user, 2026-12-04): the full mutation run of `longshore_s3_cache`, 6,424 mutants at about 80 s each on the Mac, too long for one machine at a group's end
