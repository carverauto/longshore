## Context

`add-stateright-checking` built the explorer:
- the `Chooser` (seeded or scripted);
- quiet-point states replayed from scratch;
- 128-bit digests with incidental state left out;
- the merge audit;
- the order and fault budgets;
- mutants behind `--cfg longshore_mutant`.

It was used on the HTTP pool and the mailbox. This change points the explorer at four more targets:

| Target | What checks it today | Oracle the exploration reuses |
|---|---|---|
| `longshore_file::Files` | `file_model`: 2,000 seeds × 6 campaigns × 600 steps | the model's book of what each file holds, invariants F1–F10 (`tests/model/checks.rs`) |
| `longshore_tcp::Net` | `tcp_model`: seeds × campaigns, a fuzzer form, two saved failures (`found/`) | the model's received-data checks (`tests/tcp/model/received.rs`) |
| `longshore_s3::S3` | the `store_*_sim` tests: one scenario each against the in-tree server | none: properties are new |
| TLS `Stream` | `stream/tls.rs` and `tls/adversarial*.rs`: hand-picked faults | none: properties are new |

The seeded models go deep: 600 steps, one random path per seed. The explorations go wide: every path within a few steps and faults. They complement each other, and neither replaces the other.

## Goals / Non-Goals

- **Goals:**
  - every decision of each target within stated bounds is explored, against an oracle that already exists where there is one;
  - production builds are unchanged;
  - existing seeds and saved failures replay unchanged;
  - each exploration runs on Linux CI within the `explore` job's time limit and finds its mutant.
- **Non-Goals:**
  - Google Cloud Storage. It runs through the same store and is a follow-up.
  - The ring and rustls record layers. "Same records from either provider" already requires their records to equal AWS-LC's.
  - Threads. That remains loom's job.
  - Widening the explorations that already exist.
  - Mutation testing with `cargo-mutants`.
  - Silent disk faults (the file model's `Silent` campaign) and `Net`'s lent sends and cancels: they stay with the seeded campaigns of the file and TCP models.

## Verified behaviour

What the design rests on, checked against the code and the locked crate versions:

| Fact | Where |
|---|---|
| The file model draws every decision through `Run::chance` and `Run::below` on one `Prng`. | `longshore_file/tests/model/run.rs:100-105` |
| Operations are picked by `below(100)` over weighted ranges. | `tests/model/main.rs` (`one`) |
| The TCP model generates its steps up front with its own `Rng`, as a weighted kind plus 64 bits of arguments. | `longshore_tcp/tests/tcp/model/steps.rs` (`generate`) |
| The fuzzer form reads steps from bytes, and the saved failures are in that form. | `steps.rs`, `found/*.bin` |
| The S3 store has a simulator world with the in-tree server. Behaviour is scripted per request (13 `Behavior` variants), with network `Faults` and an attempt limit. | `longshore_s3/tests/store/common/mod.rs` (`world`), `longshore_http_client/src/server/behavior.rs` |
| After the handshake, the secrets go into longshore's own record layer and rustls is dropped. | `longshore_tls/src/handshake.rs:221` |
| rustls 0.23.46 draws every handshake random (`Random`, session id, the client's extension order) from `provider.secure_random`, a public field. | `rustls/src/client/hs.rs`, `server/hs.rs`, `crypto/mod.rs:213` |
| `kx_groups` takes any `&'static dyn SupportedKxGroup`. | `crypto/mod.rs:201,367` |
| aws-lc-rs 1.19 builds an X25519 key from given bytes: `agreement::PrivateKey::from_private_key`. | `aws-lc-rs/src/agreement.rs:315` |
| The test certificates come from `rcgen::generate_simple_self_signed`: a fresh ECDSA P-256 key, whose signatures draw randomness. | `longshore_stream/tests/stream/tls.rs:63` |
| A digest that reads memory by raw offsets differs from run to run on Linux: `pool_base` follows the allocator's address (fixed in `8dcb0a29`). | `longshore_common/src/sim/digest.rs` |

Confirmed in task 1:

| Fact | How |
|---|---|
| ring 0.17 cannot be seeded: `EphemeralPrivateKey::generate` takes a `SecureRandom` sealed to ring's system generator, and nothing builds a key from bytes. | `ring/src/agreement.rs:93-106`, `rand.rs:23,62` |
| Seeded `secure_random`, a seeded X25519 group on `PrivateKey::from_private_key`, and a fixed Ed25519 certificate give a TLS 1.3 handshake whose 895 bytes are identical for one seed and different for another. Without them, two ClientHellos already differ. | spike, task 1.3 (not kept) |
| longshore's `ClientSetup` and `ServerSetup` build their provider internally (`crypto`). | `longshore_tls/src/handshake/setup.rs:44` |
| The four targets read no real clock, environment or file. Every time the S3 store uses is `io.now_ns()`, and SigV4's date is the simulator's `unix_secs`, which is virtual. | audit, task 1.4 |
| The real reads (`Instant::now`, `/etc/resolv.conf`, `std::fs`) are in the high-level client's threads and the real-kernel check suites, which are not explored. | audit, task 1.4 |
| No target holds a hash map or an address-dependent value. `wide_gcm`'s static caches CPU features: it picks a code path, not other bytes. | audit, task 1.4 |
| The seeded models' runs are fingerprinted (`file_model` and `tcp_model`, `baseline.rs`: six campaigns each). The fingerprints are the same in debug, release and Linux builds. | task 1.1 |

Diagnostic state, found by the audit, and who reads it:

| Where | State | Read by |
|---|---|---|
| simulator | trace hash; packet log (`lens`, `sent`); `disk_counters` | seeded tests, `last_packets`, getters |
| `Net` | `coverage` (counted in debug builds only) | the model test's report |
| `S3` | `credential_failures`, `store_comparisons`, `small_segment_retired` | tests, the benchmark |
| `S3` | `credential_rotations` | also the high-level client's report |
| file and TCP models | `Stats`, `trace`, `note` | their own reports |

Two fields that look like diagnostics drive behaviour, and stay in the state: `Net::ring_full_seen`, compared against the simulator's `ring_full_count`, and `S3::resolver_cycles`.

## Decisions

### One seam per model, and picks that do not multiply
- **The file and TCP models draw from a `Chooser`, not their own generators.**
  - The seeded chooser draws exactly as `Prng` does, as `add-stateright-checking` showed.
  - The file model's seeds give the same runs, which task 1.1 checks by comparing each seed's statistics and trace before and after.
  - The TCP model keeps `generate` for seeded runs and the fuzzer form for `found/`. Under exploration, each step is asked of the chooser as it is taken, so the steps are not fixed up front.
- **Under a script, an operation is picked among its kinds, not among 100 weighted slots.**
  - Weighted ranges would turn one choice into 100 answers that mostly mean the same thing.
  - So the pick asks `below(Pick, n)` over the `n` distinct operations when the chooser is scripted, and `below(100)` with the weights when seeded. Seeded streams are unchanged.
- **Arguments go through the same sizes as the simulator's.** Files and spans take the first, last and middle answers (`Kind::Size`). Connection and listener indices use `Pick` over the few that exist.
- **Model-level faults spend the fault budget.** Power loss and faults placed on single operations do, through new `Fault` labels: `PowerLoss` and `Placed`. Choosing the next operation does not.

### Bounds
- **Per target, the main bound is operations per run (steps), then faults.** Rough starting points to measure:
  - `Files`: 6 operations over 2 files, with 1 power loss or 1 placed fault.
  - `Net`: 6 steps over 2 connections, 1 fault.
  - `S3`: 2 operations in flight, 2 scripted answers other than `Normal` (retries counted), 1 network fault.
  - TLS: one pair, 1 fault, with the handshake and two records.
- **The bound kept for CI is the smallest that reaches every coverage case** (`sometimes`) within about three minutes on the CI runner. Wider runs go under `--full`. Measurements go in a table here as each target is built, as for the HTTP pool.

### Diagnostics only in real-world builds
The author of stateright: state kept for diagnostics should be structured so that model checking omits it, composed only into the real-world build. Leaving it out of the digest is not enough. The explorer replays every state from the start, so each replay would still build and update it.

- **Explorations build under `--cfg longshore_explore`**, in a target directory of their own (`target/explore`), as the loom tests do under `--cfg longshore_model`. `scripts/test-explore.sh` sets it, and the `unexpected_cfgs` check-cfg lists it.
- **Counters become zero-sized under the cfg.** `longshore_common` gets a counter type, `Count`, which is a `u64` normally and zero-sized under `longshore_explore`; its getter then returns 0. The simulator's `disk_counters`, the S3 store's four counters and the HTTP client's and server's counters use it. Production builds compile it to the `u64` they have now, so nothing changes for them.
- **Logs and traces go as well.** Under the cfg, the simulator keeps no trace hash and no packet log (`trace_hash` and `last_packets` return nothing), `Net`'s `coverage` is zero-sized, and the models' `Stats`, `trace` and `note` compile to nothing.
- **Digests then name these fields without reading them.** The exhaustive destructuring stays, so a new field still fails to build until it is decided.
- **The same applies to the existing explorations** (the HTTP pool and the mailbox) once the cfg exists.
- **The cost is measured, not assumed.** Each group records the replay rate with and without the cfg, beginning with the HTTP pool's 613,791 states.

**As built (group 2).** Measured on the HTTP pool's exploration with two faults and two departures (613,791 states, 16 threads, macOS), and the real mailbox (383,181 states), three runs each:

| Build | Pool | Mailbox |
|---|---|---|
| before | 24.6–26.2 s | 2.06–2.19 s |
| diagnostics compiled out | 24.9–25.2 s | 2.17–2.19 s |
| and the pool digested by its nonzero words | 19.0 s | 1.95–2.01 s |
| and the server's objects by what they hold | 16.0–17.0 s | — |

In the Linux container (4 threads), the same pool exploration took 90.8 s before this group and 30.4 s after it; the one with one fault and three departures 35.4 s and 11.9 s.

Compiling the diagnostics out changed nothing measurable: they were a multiply per completion, a store per packet and a handful of counters. It is kept for what it is, a build of the explorations with no diagnostic state for a digest to leave out. The time went elsewhere, as a profile of the pool showed: four fifths of the explorer's work was the digest, hashing about 48 KB of the simulator's buffer pool, mostly bytes nothing had written, at every quiet point of every replay, and the in-tree server's object slots whole, room behind their lengths included.
- **The pool goes in by its nonzero words.** Each nonzero 8-byte word goes in with its offset, and each live run ends with a marker no offset can be. That fixes every byte, zeros included, and the zeros are only read (`Digester::sparse`). The test `where_a_byte_lies_in_the_pool_counts_and_zeros_do_not_hide_it` checks that the position still counts.
- **A server object goes in by what it holds.** An empty slot is rewritten in full before it is read, so only its being empty goes in. A stored one goes in by its target, data and describing lines up to their lengths. The multipart `assembly` buffer is scratch, filled before every read, and is left out.

What remains of the profile: the digest is no longer the bulk of the work. The lock waits of stateright's checker threads come next; they are outside this change. Building a fresh simulator for each replay comes last, and that cost is what the scenario needs.

### As built (group 3): the file set
**The seam.** The model's draws go through typed helpers on `Run`, each drawing exactly as before when seeded (`file_model`'s baseline fingerprints are unchanged):
- `which(n)`: a file, a name, a kind; every answer explored (`Kind::Act`, a new kind that spends neither budget);
- `kind(weights)`, `op(weights)`: a weighted pick, one answer per outcome; `op` picks among an exploration's palette;
- `size(n)`: the middle answer, or the smallest, middle and largest when wide;
- `option(per_million)`: the likelier answer, or both when wide;
- `fault(fault, per_million)`: spends the fault budget (`Fault::PowerLoss`, `Fault::Placed`, both new).

Under a script the model draws through the simulator's chooser (`SimIo::chooser_mut`), so one list answers the model's decisions and the simulator's in the order they are asked.

**The digests.** Three costs had to go before the file set could be explored at all:
- **The simulated disk** allocates every file at its largest when it is built and derived `Hash` over all of it. It now has a digest of its own (`disk_digest.rs`): each used file up to the size a read can reach, poisoned bytes only where their mask is set, names up to their lengths, the write log's live entries and the bytes they point to. That rests on the disk zeroing a gap before a file grows over it, zeroing a slot when it is taken, and zero-filling a read past the durable size; the scratch buffers are left out.
- **The model's book** keeps seven arrays of 32 K entries per inode. An inode now records how far any array has changed (`touched`), and goes in only up to there.
- **The spy's record** goes in only from the model's `mark` on, numbered from it; its counters, which only grow, go in as the operations outstanding.
- `Files` goes in by its live records and queues, a free operation record by its generation only.

**Bounding.** Three operations drawn from all 18 kinds already make 294,126 distinct states. Which parts of the digest kept them apart was measured: the rig alone, 216,599; the model's book alone, 289,972; neither, 355. So the states differ in what the operations did, not in history. The explorations are therefore bounded by what they visit, as stateright's author advises: a palette of operation kinds per exploration, and for durability each operation run to its end before the next, with every run ending in a power loss outside the fault budget, so that whatever was promised durable is checked.

| Exploration (macOS, 16 threads) | States | Time |
|---|---|---|
| durability: SyncFails, 6 kinds, settled, power lost at the end, 4 operations, 1 fault | 155,827 | 14.7 s |
| every kind in flight, clean disk, 3 operations | 294,262 | 22 s |
| reported faults in flight, 8 kinds, 3 operations, 1 fault | 396,644 | 31.5 s |
| power loss in flight, 8 kinds, 3 operations, 1 fault | 126,824 | 10.4 s |
| durability over 5 operations (`--full`) | 3,097,046 | 286 s |
| reported faults in flight over 4 operations | more than 9.4 million | more than 15 min; not kept |
| power loss in flight, 8 kinds, over 4 operations | 19,563,580 (50 million generated) | 1,012 s; not covered, dropped (see below) |
| power loss with durable work in flight: 5 kinds, 4 operations, 1 fault | 54,797 | 5.3 s |
| the same over 5 operations (`--full`) | 509,663 | 39 s |

The same counts in the Linux container (4 threads): the four CI explorations together in 224 s, the mutant's in 57 s.

**Why one run seemed to fail.** The power loss in flight over four operations stopped after 19,563,580 states and was reported "not covered ... at its time or state limit", which read as a failure below both limits (an hour, 50 million states). It was the state limit: stateright's `target_state_count` counts every state generated, those merged away included (`bfs.rs`, `state_count` is incremented before the check for a state seen), and 50 million had been generated. Nothing in the file set or the digests was wrong. The explorer now reports both counts ("covered N states (G generated)") and names the limit a run stopped at ("at its limit of G generated states", or "at its time limit"); its self-tests check which. The file explorations bound by time, with the bound on states out of the way. That run is not kept: its palette had no directory sync, so a power loss in it could check only C12, never a promise of durability. It is replaced by the power loss with durable work in flight (open, write, sync, directory sync, turns), which runs in CI at four operations and under `--full` at five.

**What the exploration found.** Before the mutant was in, the durability exploration over five operations broke the contract on the code as it is. The list of answers replayed to a run that opened a file, opened the root twice, synced it through one handle (failed), synced it through the other (succeeded), and lost power: the model held the file's name durable, the disk had lost it. The disk was right: a sync that fails leaves what it covered never durable, whatever a later sync says (`simulated-disk`, "Failed sync"; `file-io`, "One error type and failed syncs"). The model re-stamped the names with the clock at the failure, and a later good sync then made them sure. It now marks them as needing a sync that cannot come, until they change again, and the epoch's directory likewise. The seeded model had never reached this (it needs two handles on one directory and a failed sync between them). It is a bug of the oracle, not of `Files`.

**The mutant.** `file_sync_reports_unsynced` reports a failed sync as done and leaves its file unpoisoned (`complete.rs`). The durability exploration finds it: a directory sync that failed is reported good, the model holds the name durable, and the power loss at the end shows it gone (F8).

### As built (group 4): `Net` over plain connections
**The seam.** The seeded model keeps its steps made up front (`generate`) and its fuzzer form, so its baseline and `found/` replay as before. An explored run is driven step by step instead:
- **Every run starts alike**, with no decision asked: the server listens, the client connects in the exploration's receive mode (ring, direct, or pages), and the backend turns until each side holds its connection; the campaign's faults come on after.
- **Each call is drawn** from the exploration's palette (`Kind::Act`), with its side and its arguments from a short table: one of the model's five frame lengths for a send, as many events and frames as there are for a pull. Not raw words, which would be answers that mostly mean the same.

**The digests.** `Net`, the kernel transport, the TLS holder (a stream with TLS on has no digest yet, so a TLS run fails here, not by merging), and the check world, all under a `sim` feature on `longshore_tcp`. `Net` goes in by its live rings and stacks; `working`, refilled by every poll, and its coverage are left out. Its nested types derive `Hash` under `sim`. `Net`'s coverage tables (`Hits`) are zero-sized under `--cfg longshore_explore`, the model's `Stats` are `Count`s.

**A cost the profile found.** The simulator's receive area derived `Hash`, and with it hashed a `u16` for every byte of the area (32 K of them), at every quiet point. It now goes in by its live stacks and the offsets of the pieces out. Same states, the delivery exploration over four calls from 42 s to 6.5 s.

**Incidental state, measured.** Leaving out the time (the simulator's and `Net`'s, and the deadlines) and `Net`'s turn counter, three calls with one fault go from 169,772 states to 167,538, and with both left out the merge audit fails: they are not incidental. The space is the calls and where a fault can fall in them.

**Bounding.** As stateright's author advises, "only visiting cases where a client sends up to two messages":
- **A cap on frames sent** (`Nets::sends_max`): once reached, the calls left turn, pull and release. Delivery over four calls with one fault, at most two frames: 154,609 states in 10 s, against 2,239,358 in 130 s without the cap.
- **The card's own course, usual in pages.** Each piece the simulated card cuts asks up to four decisions (where it joins, whether it starts a page, how long the card waits), none of them faults; in pages three calls without faults made more than 13 million states. A script can now take draws of a kind as usual, without asking (`Script::usual`, `Bounds::usual`): the common side of odds, the middle of a wait. The card's waits and a zero-copy send's linger are their own kind, `Kind::Wait`, so that sizes faults use (a partial receive's) are still explored. Pages delivery takes `Odds` and `Wait` as usual: 26,080 states. Ring and direct delivery explore them.

| Exploration (macOS, 16 threads) | States | Time |
|---|---|---|
| ring delivery: 4 calls, up to 2 frames, 1 fault | 154,609 | 9.7 s |
| direct delivery: the same | 103,874 | 6.9 s |
| pages delivery: the same, the card at its usual course | 26,080 | 4.3 s |
| endings under resets: send, pull, close, shut down; 4 calls, 1 frame, 1 fault | 38,736 | 3.5 s |

**The mutant.** `tcp_frame_tail_dropped` drops the last byte of the piece that completes a frame which came in several (`spill.rs`, `fill_assembly`). Ring delivery finds it: the model checks every frame's bytes.

### As built (group 5): the S3 store
**The world.** The store, the in-tree server and a credentials file the store rereads, on one simulated `Io` (`tests/store/s3_explore`). A run makes a few calls from the exploration's palette: an operation (store, fetch or erase, on one of two keys), letting time pass until an operation ends (or 300 ms), or an operator's move (the credentials file rewritten with a new key; that key allowed at the server; the old key is never revoked). With each operation the server's answer to the next request is drawn: as it should be, or slow down, a server error, the connection closed, or a fetched body with one bit flipped (`FlipBit`; to a store or an erase it is as it should be). Every store sends its CRC-64/NVME and the server keeps it, so every fetch of a stored object can be checked. The network's faults (resets, short sends, partial receives) come on once the world is up.

**The properties**, judged as each operation ends: it ends once; one reported stored is what the server holds, unless an erase of the same key was in the run; bytes reported fetched are the bytes stored (every store writes the same bytes, so that holds whatever the order of operations on a key) and were checked against the server's checksum, so a body with a wrong checksum is retried or fails, never accepted (a store that accepted one is found with one flipped answer, and the operations exploration must reach the case of a fetched body failing its checksum: a fetch failed on a mismatched checksum, or a fetch that drew the flipped body, in a run where no network fault fired, retried or failed); no operation takes more attempts than the store's limit; no caller's request is refused for its signature (a 403, which signing with the new key before the server accepts it would bring). At the end every operation has ended. The first version of the store's property ignored a concurrent erase of the same key, and the exploration showed it: a store retried after a server error, an erase in between, `Stored` reported with nothing on the server. That was the oracle's mistake, not the store's.

**Incidental state, measured.** Leaving the simulator's time out changes 59,933 states to 58,289 (measured before the flipped body was drawn): not where the space is, so it stays. A free slot is written in full when it is taken, so only its being free goes in now, and a busy one by its path and query up to their lengths; at these bounds no state merged that had not before (a free slot is seldom taken again in a run), but none can be kept apart by what a finished operation left. The store's counters are `Count`s.

**Bounding**, as for `Net`: a palette of calls, at most so many operations in a run (the counterpart of frames sent), at most so many of the server's answers not as they should be, one fault of the network, and the store's limit of attempts at two, so that one bad answer and one fault use it up.

| Exploration (macOS, 16 threads) | States | Time |
|---|---|---|
| operations: 4 calls, up to 2 operations, 1 bad answer, 1 fault | 73,815 | 7.3 s |
| rotation: store, time, rewrite the file, allow the key; 5 calls, 1 operation, 1 bad answer, 1 fault | 19,726 | 6.4 s |
| operations over 5 calls, up to 3 (`--full`) | not run | |

**The mutant.** `s3_retry_past_limit` allows one attempt more than the limit (`outcome.rs`). The operations exploration finds it: an operation failed by the server and the network, then a third attempt.

**Multipart** (`s3_explore/multipart.rs`, task 5.7). Its course is fixed: begin with checksums, store two parts at once, then complete with the whole object's CRC-64/NVME or, as the explorer chooses or when a part failed, abort. With each request the server's answer is drawn: as it should be, slow down, the connection closed before the request is carried out, or after it, the response lost (`ApplyThenClose`, which the operations exploration does not draw). The server keeps each part's checksum, as S3 does; without that it refused every completion that listed them. As each operation ends: once, within its attempts; a part with its bytes' checksum; a completion is the two parts, in order, on the server; an abort leaves no object. At the end no upload is left on the server but those lost answers to the begin left behind, as the store documents. The exploration's first version allowed one fewer than that: when a begin fails, every attempt may have opened an upload whose answer was lost (one carried out, then a reset after the next). The oracle's mistake again. The store's world is now built in one place for every exploration of the store (`setup.rs`); the operations and rotation explorations cover the same states as before. The part bodies left in their buffers are not measured as incidental: every path writes the same bytes into them, so they cannot keep two states apart.

| Exploration (5 steps) | States | macOS, 16 threads | Linux, 4 threads |
|---|---|---|---|
| up to 3 bad answers, 1 fault | 20,416 | 1.4 s | 5.1 s |
| up to 2 bad answers, 2 faults | 232,231 | 7.4 s | 27 s |
| 1 bad answer, 1 fault, 1 departure (`--full`) | 326,139 | 17 s | not run |
| up to 3 bad answers, 2 faults (`--full`) | 579,021 | 18 s | not run |

**Not explored yet.** Google Cloud Storage.

### As built (group 6): TLS
**The seeded handshake** (`longshore_tls::seeded`, feature `seeded-tls`). rustls holds `secure_random` and its key-exchange groups as `&'static`, so a generator per provider would have to be leaked once per replay. Instead both are statics that draw from a splitmix64 state per thread, and `seed(n)` sets the calling thread's: a run that seeds its thread before its handshakes gets the same bytes at every replay, whatever ran on the thread before. The one group is X25519, its key built from the draws through aws-lc-rs `PrivateKey::from_private_key` (aws-lc-rs becomes a direct, optional dependency; it was already in the tree under `aws-lc`). `ClientSetup::seeded` and `ServerSetup::seeded` restrict the suites as the others do; the server sends no tickets and keeps no session store. As the setups then hold no state of their own, one pair is built per process, not per replay as planned. The stream exploration's certificate is a fixed Ed25519 one compiled in (`seeded::{CERT, KEY, NAME}`); `Net` over TLS seeds the model's own fixed Ed25519 certificate, so the seeded model's baseline is untouched.

**Where the feature lives.** `seeded-tls` is a feature of `longshore_tls`, `longshore_stream` and `longshore_tcp`, and the explorations over TLS require it (`required-features`, or `cfg`), instead of the planned dev-dependency: a dev-dependency on `longshore_tls/seeded-tls` would pull AWS-LC into the TLS-off and single-provider lint builds, which exist to check the code without it. The facade forwards it nowhere. CI reads `cargo tree -p longshore -e features -i longshore_tls` under the default, `sim` and all-features builds and fails if `seeded-tls` is on; forwarding it from the facade's `sim` was checked to fail it.

**The digest.** A TLS stream now has one (`longshore_stream/src/digest.rs`): every field of its TLS state, each direction by its provider and sequence number, and a fold of every byte its handshake wrote and read (`heard`), since rustls cannot be looked into and its state, with seeded randomness, is a function of those bytes; after the handshake the keys are too, so the fold stays. The TLS buffers leave the simulator's digest, and only what a stream will read again goes in (`Stream::live`, read through `SimIo::peek`): the ciphertext still to send, the ciphertext received and not opened, the content opened and not handed out.

**Incidental state, measured** (two faults, one departure from the first order):

| Digest | States | Time (macOS, 16 threads) |
|---|---|---|
| every byte of every buffer | 25,329 | 4.0 s |
| the TLS buffers by their live bytes (kept) | 24,813 | 2.9 s |
| the TLS buffers left out entirely | the merge audit fails | |
| the streams' state left out entirely (unsound, an upper bound) | 23,838 | 4.1 s |

Spent ciphertext and opened records were the incidental state, and taking only live bytes is a third faster as well. Leaving the streams' fields out altogether merges only 6% (and the audit does not see it), so the fields left from the last send or receive, a part of that, are kept rather than split by whether an operation is in flight. Time stays, as before.

**The stream exploration** (`longshore_stream/tests/stream/tls_explore`). A client and a server stream on the simulator, each on a fixed course: both handshake, the client sends two records of 100 bytes and a close, the server reads in pieces of 64 (so each record is opened where it lies and handed out in two). No palette: what the explorer chooses is the network's faults (flipped bits, resets, short sends, partial receives, completions held back) and the order of completions; each step is one tick. A side that ends closes its socket, as an owner would; a timer gives each run a patience, so a side left waiting for bytes that never come ends as stalled instead of the simulator spinning to a deadlock.

**The properties.** At every receive, the server's bytes are the next the client sent, and no more than it has handed to its stream; a close comes after all 200 bytes. At the end: with no fault that changes bytes or ends the connection, both sides finish; a flip after the handshake keeps the server from finishing. Two first versions of the end property were the oracle's mistakes, each shown by a replay: a flip during the handshake may change nothing (the bit was in a plaintext record's `legacy_record_version`, which RFC 8446 says to ignore, and both sides rightly finished), so there only the per-byte check holds; and a flip in a record's length leaves the server waiting for a record that never completes, so it ends with the connection, not with a TLS error. Coverage: both finished, a flip during the handshake, one in a record, a reset.

| Exploration | States | macOS, 16 threads | Linux, 4 threads |
|---|---|---|---|
| stream pair, 2 faults, 1 departure | 24,813 | 3.5 s | 5.9 s |
| stream pair, 3 faults | 31,841 | 3.6 s | 6.5 s |
| stream pair, 3 faults, 1 departure (`--full`) | 270,795 | 16 s | not run |
| `Net` over TLS, ring delivery, 1 fault | 36,875 | 7.2 s | 49 s |
| `Net` over TLS, direct delivery, 1 fault | 28,709 | 7.2 s | 50 s |

**`Net` over TLS.** Group 4's delivery exploration with `Nets::tls()`: the explored world built with `World::new_tls` and seeded setups, the thread seeded at each build. It fits in CI.

**The mutant.** `tls_flip_delivered` hands out a record that fails authentication as if it had not (`records.rs`). The stream exploration finds it with one fault.

### As built (group 7): wiring and checks
- `scripts/test-explore.sh` takes the features a package needs (`FEATURES`): the stream pair with `seeded-tls,sim`, the TCP model with `seeded-tls`. The S3 binary runs whole, its operations, rotation and multipart explorations. `--full` adds the long runs of each target, `--mutants` the seven mutants; the `unexpected_cfgs` check-cfg lists them all.
- The explore job lints every explored crate under `--cfg longshore_explore` with its `sim` and `seeded-tls` features. The whole of `test-explore.sh --mutants` takes 14.5 minutes, building included, in the Linux container on 4 threads (measured before the S3 store's flipped body was drawn), within the job's 30 minutes, which stay as they are.
- Checked: `cargo fmt`; clippy with every feature, with none, with each other TLS provider alone, under `--cfg longshore_explore` and under `--cfg longshore_model`; the license headers; the packaged manifests leave stateright out (seven crates now); the facade's normal dependencies are the same as on `main`, and no build of it turns on `seeded-tls`.

### Digests: `sim` features, nothing incidental
- **Values hash, states digest** (after group 7). A plain value (an id, an error, an outcome, a configuration) derives `Hash` in every build. A state whose digest leaves something out (the simulator and its parts, `Files`, the HTTP client and server, the mailbox, the store and its slots, a stream, `Net` and its transport, the models' books) implements `longshore_common::sim::digest::Digest` instead, only with `sim`, so that its partial view is never taken for an ordinary hash; `Digest` covers slices, vectors, arrays, boxes and options of such states. Every exploration covers the same states as before, on macOS and Linux (measured before the S3 store's flipped body was drawn).
- **Each crate gets a `sim` feature.** `longshore_file`, `longshore_tcp` and `longshore_s3` each get one, forwarding to `longshore_common/sim`. Their digests are hand-written, with exhaustive destructuring, so that a new field fails to build until it is decided. Plain values derive `Hash` in every build, as the first bullet says.
- **What enters raw, by target** (diagnostics are already gone; see above). Times, ids and generations were planned to enter as time remaining and as ranks; each was measured, and none is rewritten:
  - **`Files`:** ticket and operation ids and generations enter as they are; ranks were not needed.
  - **`Net`:** deadlines and connection generations enter as they are: leaving them out breaks the merge audit.
  - **`S3`:** `State::Waiting { until }` and the credential reread time enter as they are: leaving them out moved nothing. `resolver_cycles` enters as it is, a count that drives behaviour.
  - **The models' books** (the file model's `State`, the TCP model's `Side`s and `Paged`) are part of the state.
- **Memory is read through the view the code uses.** Every offset is relative to the base the code indexes from, never the raw allocation. Each target is explored in the Linux container before its tasks are marked done, because macOS hides address-dependent digests.

### TLS: a seeded handshake for the simulator only
- **The provider.** `longshore_tls` gets a feature `seeded-tls`, separate from `sim`. Under it, `seeded_provider(seed)` wraps the AWS-LC provider with two changes:
  - `secure_random` is a generator seeded with `seed` (a small counter-based generator, no new dependency);
  - `kx_groups` is a single X25519 group whose private key comes from the same generator, through aws-lc-rs `PrivateKey::from_private_key`.
- **The certificate.** Explorations use one fixed Ed25519 key and certificate, built once per process, because Ed25519 signatures are deterministic. Session tickets are off.
- **Why a feature of its own.** A predictable handshake is a vulnerability.
  - No facade feature forwards `seeded-tls`, not even `longshore/sim` (which the documentation build turns on). Only the explorations' own builds do (`--features seeded-tls`); a dev-dependency would pull AWS-LC into TLS-off and single-provider lint builds.
  - A CI step reads `cargo tree -e features` for the facade under its default, `sim` and all-features builds, and fails if `longshore_tls` has `seeded-tls` on.
  - Alternative considered: explore only the record layer, with the handshake done outside the explorer. Rejected, because it leaves the handshake's short transfers, resets and flips unexplored, and that is where the stream's error paths are.
- **AWS-LC only.** Under `ring` or `rustls`-only builds the seeded provider does not exist and the TLS explorations are compiled out.
- **Seeded setups, built once per process.**
  - `ClientSetup` and `ServerSetup` build their provider internally, so `seeded-tls` adds constructors, `ClientSetup::seeded` and `ServerSetup::seeded`.
  - rustls holds the provider's parts as `&'static`, so the generator's state is not in the provider but a seeded sequence per thread, set by `seeded::seed(n)`. The setups then hold no state of their own: one pair serves every replay, and each replay seeds its thread before its handshakes, so one replay's draws never carry into the next.
  - The Ed25519 certificate is shared across replays too; it holds no state.
- **The TLS digest.**
  - During the handshake, rustls is opaque. It is identified by the phase and a running digest of the bytes fed to it and taken from it. With seeded randomness its state is a function of those bytes.
  - After the extraction, rustls is gone, and the digest is the record layer's own state: sequence numbers, buffered partial records, close state. The handshake's running digest stays, so states from different handshakes are not merged.

### Properties
- **`Files`:** F1–F10 after every step, and every accepted operation reported exactly once. After a power loss, each file holds what the book says survived.
- **`Net`:** the model's checks. Every frame sent is received whole and in order, or the connection ends with an error both sides see. Lent buffers come back.
- **`S3`:** the five properties in the spec. "Stored only if the server stored it" reads the in-tree server's objects. "Never signed with an unvalidated credential" checks that no operation ends refused for its signature (a 403), which a request signed with a key the server has not accepted would bring.
- **TLS:** the reader never delivers plaintext the peer did not send, compared against what the peer's test driver sent. A flipped bit ends the reading side with an error. A close arrives after every byte sent before it.
- **Coverage cases (`sometimes`)** for each: at least one of each fault kind fired, one of each outcome, and for TLS a flip during the handshake and one after it.

### Mutants
One per target, in code its properties cover, so that finding it proves something:
- `file_sync_reports_unsynced`: a sync is reported done without marking its data durable, so power loss breaks "what survived".
- `tcp_frame_tail_dropped`: the last piece of a frame split across receives is lost.
- `s3_retry_past_limit`: one retry too many is allowed.
- `tls_flip_delivered`: a record that fails authentication is delivered anyway.

Each is a behaviour change, not a ghost flag, which the review of `add-stateright-checking` showed proves nothing. The exact place is chosen when the exploration is built.

### Order
1. `Files`, the cheapest, with an oracle in place.
2. `Net` over plain connections; it has already caught bugs and is the largest.
3. `S3`.
4. TLS, which needs the seeded provider, then `Net` over TLS.

Each target is a task group of its own and lands in its own commits, so the change can stop after any group.

## Risks / Trade-offs

- **State explosion in `Net`**, with many modules and 27 requirements. Mitigation: few steps, one fault, the order budget. Depth stays with the seeded model.
- **A hidden source of nondeterminism** (an unseeded random, an address, a real clock, or a seeded setup shared across replays). Mitigation: the merge audit fails on it, as it did for `pool_base`; the "same seed, same bytes" test; and the Linux container run before each group is marked done.
- **Code that behaves differently under `longshore_explore`.** Mitigation: the cfg only replaces counters, logs and traces. A field that drives behaviour (`ring_full_seen`, `resolver_cycles`) is never one of them. The seeded tests and the workspace tests run without the cfg, as before.
- **The models' seeded streams change by accident.** Mitigation: task 1.1 records each seed's statistics and trace hash before the seam, and requires them unchanged after it.
- **CI time.** Mitigation: three minutes per exploration in CI, and the rest under `--full`.
- **The seeded provider reaches a production build.** Mitigation: a feature of its own, never forwarded, and the `cargo tree` check in CI.

## Migration Plan

None: tests and test support only, behind features and cfgs. Rollback is reverting the change's commits.

## Open Questions

- The bounds above are starting points and will be measured in each group.
- Whether `Net` over TLS fits in CI time, or goes under `--full` only. (Settled in group 6: it fits.)
