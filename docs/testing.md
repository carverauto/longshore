# Building, testing and running against a store

## Requirements


- Linux 6.1 or later, on x86-64 or AArch64. Older kernels are not supported.
- A recent stable Rust toolchain.

The simulator, unit, property, and portable `kqueue` backend and client tests
run directly on macOS. Anything that uses `io_uring` (or Linux `epoll`
real-kernel checks) has to be cross-compiled and run on a Linux host.

## Build and test


```sh
cargo test --workspace          # unit, simulation and property tests
cargo test --workspace --exclude longshore-bench --exclude longshore_tls --no-default-features  # plain build without TLS
cargo test -p longshore_tls -p longshore_stream -p longshore_http_client -p longshore_s3 --no-default-features --features ring    # TLS through ring; likewise `rustls`
cargo test -p longshore_common --features fault-injection               # stale-readiness and fault-injection tests
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy --workspace --exclude longshore-bench --exclude longshore_tls --all-targets --no-default-features -- -D warnings
./scripts/test-model.sh         # the client's hand-offs, model checked
./scripts/test.sh               # the tests and the model, then the real-kernel checks
./scripts/test-changed.sh       # only what the branch's changes can affect (the gate's test command); --list to see the plan
cargo bench -p longshore-bench --bench <name>   # criterion microbenchmarks (see bench/README.md)
```

`scripts/test-linux.sh` runs the real-kernel checks and needs no
configuration. On Linux it builds the check programs and runs them on that
machine. Elsewhere it starts a Linux container with `docker` or `podman`
and runs itself there, on the kernel of the container host. The list of
checks is `scripts/linux-checks.sh`.

For a kernel or hardware the machine at hand does not have, it then runs
the same checks on other machines over SSH: those listed in
`scripts/test-hosts`, which is part of the repository, and those given as
parameters, each a `<rust-target> <ssh-destination>` pair:

```sh
scripts/test-linux.sh aarch64-unknown-linux-musl user@arm-host
```

If no Linux kernel can be reached, or one of those machines cannot, the
script exits non-zero and says that `io_uring` was not exercised. It reads
no environment variable and no file outside the repository.

`scripts/test-model.sh` builds `longshore_mailbox` and `longshore_s3` with their
locks, atomics and thread parking replaced by
[loom](https://github.com/tokio-rs/loom)'s, and runs the queue, slot, and client
hand-offs between callers and I/O threads in every order loom reaches with one
or two forced thread switches. A wake-up that could be lost shows up there as a
thread left waiting. loom is only in that build.

`client_faults`, one of the check programs, makes a running client's rings
fail and tears clients down with work in flight. It is built with the
`fault-injection` feature, which is off everywhere else.

## The cache's four checks

`longshore_s3_cache` is built under four checks, each in place before the code
it checks (`openspec/changes/archive/2026-12-04-add-s3-cache`, the `cache-verification`
specification). A group of that change's tasks was closed only when all four
passed for what the group added.

```sh
cargo test -p longshore_s3_cache                 # simulation, units, the allocation guard
./scripts/test-explore.sh --mutants           # every exploration, the cache's among them, and each deliberate bug
./scripts/test-model.sh                       # the loom models, the cache's among them
./scripts/test-mutants.sh                     # cargo-mutants over the lines this branch changed
./scripts/test-mutants.sh --full --crate longshore_s3_cache --jobs 4   # over every mutant of the cache (shard it: --shard K/N on each machine)
```

| Check | Where | What it finds |
|---|---|---|
| Simulation | `tests/sim`, `tests/units`, `tests/store`, `tests/fill`, `tests/alloc` | Wrong behaviour on the orders and faults a seed draws: hand-driven clients against the cache on `SimIo`, under short sends, cut receives, delays, resets and refused connects, the cache's own books checked after every step (`Cache::audit`), and nothing allocated after build. `tests/units` decides every completion itself on a backend that does nothing, for the transitions the simulator cannot produce. `tests/store` has the storage half: its index and memory tier with no backend at all, and its disk tier on the simulated drives, under every fault they have (torn, lost and misdirected writes, read errors, flipped bits), each placed and at a rate, with the store's books checked after every call (`Store::audit`) and every block read back compared with the block that was kept; and its log across a process killed at every tick of a run and of the start that follows (`SimIo::process_exit`), a reboot, other files, and a log damaged or cut; and planned stops: power lost, the process killed and an operation failed at each point in turn of a stop and of the start after it, across a reboot and within one boot, and many lives one after another on the same drives, each ended one of six ways (`tests/store/cycles.rs`), on drives that work and on drives that fail; and the log rewritten while the store runs (`rewriting.rs`): the same work tick for tick as with no rewrite, a kill at every tick of one, and every operation failed in turn under load. `tests/fill` has the filling half: its claims with no backend, checked after every call (`Claims::audit`) and against a model in a property test; and its fetches against the in-tree origin on the same simulated backend, through the real S3 store (`tests/common/origin.rs`): blocks and first sights, an object changed or gone behind the cache, answers that are not the block (another range, a short body, the whole object, bytes of another version, damage the checksum shows), statuses, lost answers and deadlines, and every refusal; a burst of misses at the bound and through the waiting room, in the order it came; and requests that hang or are merely slow, raced once after the delay the cache chose from its own fetches, with the books of fills and store checked after every call (`Fills::audit`); a trace hash for each path of a fill (`paths.rs`); and a campaign by seed against an origin told at random to stall, reset, cut bodies short, answer with other ranges and with statuses while its objects change underneath (`campaign.rs`), every block the store holds compared with the object its version names |
| Transparency | `tests/transparent` | Any difference between what a client sees at the origin and through the cache: each call of S3's object API, with every header S3 takes, sent to the in-tree origin directly on one simulated backend and through the cache on another built alike, under each mode, on a miss and on hits from memory and disk; status, lines and body held line for line and byte for byte (the order of lines of different names aside, and per-request lines where the cache served a hit), and every request the origin heard compared header for header |
| Exploration | `tests/explore`, with stateright | Every order of completions and every placing of faults within small bounds: the cache serving two clients, and its store with both tiers and a log, where the driver's next act or the backend's next completion is the chooser's to say at every step and the process is killed at any point, twice, or once with an operation held back, and started again on the same files; and the store across a planned stop, the start after it in the same boot or the next, and that start's writes to the chunks the stop wrote, with the process killed or the power lost at any point and all, none or a part of each unsynced write left; and the store with its log rewritten whenever it has doubled, and a kill anywhere; and the fills, with requests that read both blocks of an object through the S3 store from the in-tree origin, one fetch at a time with room for one more and a slow one raced, while the origin stalls a request, a connection is reset and the object is stored anew underneath; serving with a block evicted while a zero-copy send of it is in flight (a wrapper checks no one writes a buffer before its send's last completion), a client hanging up anywhere in its answer, and refusals answered byte for byte alike whether or not the object is there; and each consistency mode, with writes through and around the cache placed anywhere around two clients' reads; and two nodes of a cluster whose maps change at any point, a request relayed between them at most once. A deliberate bug for each must be found (`--cfg longshore_mutant=`: `cache_short_send_starts_over`, `cache_stale_write_believed`, `cache_log_before_write`, `cache_mark_not_retracted`, `cache_fill_without_if_match`, `cache_hold_released_early`, `cache_write_not_forgotten`, `cache_hop_unmarked`) |
| Loom | `tests/model` | Interleavings of threads over what more than one thread reaches. A `Cache` is neither `Send` nor `Sync`, checked when it is compiled, so that is two things so far: the stop asked through a `Stopper`, and the counts a shard posts on a `board` for another thread, of which every read is of one post, whole |
| Mutation | `scripts/test-mutants.sh` | Code the other three run but do not check |

**Reading a mutation run.** `cargo-mutants` makes one small change at a time
(a comparison turned round, a function's body replaced by a constant),
builds, and runs the crate's tests. Its results are in
`target/mutants/<crate>/mutants.out/`: `caught.txt`, `missed.txt`, `timeout.txt`
and `unviable.txt` (mutants that do not compile, which count for nothing).

- A mutant in `missed.txt` survived: every test passed with the change in
  place. Write the test that fails with it. If no test can tell it from
  the original (a count nothing reads, a diagnostic string), list it in
  `.cargo/mutants.toml` as one pattern with the reason. Never a file or a
  module.
- A mutant in `timeout.txt` hung. Everything in the cache is bounded, so the
  change removed a bound no test asserts: add the assertion, or the bound.
  In a reader of bytes, a mutant that keeps a loop from moving forward
  (`+= 1` to `*= 1`) hangs every test that reaches the loop: the hang is
  the only thing that can show it, and it is listed with that reason.
- `cargo mutants --list -p longshore_s3_cache` names every mutant; the name is
  what an exclusion's pattern is matched against.
- After a full run, what was fixed is checked again without another full
  run: the mutants on the lines changed since (`cargo mutants -p
  longshore_s3_cache --in-diff <diff>`), and the ones that survived or hung,
  by name with their line numbers left out (`--re`). `--re` and the
  exclusions do not reach a mutant that deletes a field of a struct
  expression (cargo-mutants 27.1.0): a run narrowed with `--re` runs every
  such mutant of the crate as well, so narrow it with `--in-diff` too, a
  diff of the lines in question. A mutant's build caps lints at warnings
  (`cap_lints`), so CI's `RUSTFLAGS=-D warnings` does not make a mutant
  that leaves an argument unused unviable. A pass of a few
  hundred mutants takes minutes; the full run of the cache, 6,424 mutants
  at about 80 s each on an Apple M-series machine (2026-12-03), takes a
  day and a half on one machine, so it is cut into shares
  (`--shard K/N`) that machines run side by side.
- Every mutant runs every test, so a slow test is paid for some six
  thousand times: a long sweep is cut into tests that run side by side.

The tool is installed where it runs (`cargo install --locked
cargo-mutants`, 27.1 or later) and no crate depends on it; nothing in the
sources is there for its sake.

Beyond the cache, the same run mutates the readers and validators of
bytes from outside the process, where a mutant is most likely to live
on unseen: HTTP heads and chunked bodies (`longshore_http_client`), DNS
messages (`longshore_dns`), the checksums (`longshore_crc`, but for the
kernels of one architecture), TLS records (`longshore_tls`), the S3
store's answers, header values, files and signature checks
(`longshore_s3`), the statechart notation's checker
(`longshore_statechart`) and the write-ahead log's opening of its pool:
reading it, choosing between copies, walking each log, judging it, and
the codecs of its entries and header (`longshore_wal`).
`.cargo/mutants.toml` names the files. Each mutant runs against its own
crate's tests; the write-ahead log's against its fast targets alone
(`wal_units`, `wal_props`, `wal_contract`, `wal_alloc`, and `wal_model`
in debug, where its explorations are ignored), which take some twenty
seconds a mutant with eight run at once. A pull request checks the
mutants of the lines it changed in any of them; a full run is asked for
by crate, and narrowed by a pattern after `--`:

```sh
./scripts/test-mutants.sh --full --crate longshore_dns --jobs 6
./scripts/test-mutants.sh --full --crate longshore_http_client --jobs 6 -- --re 'src/chunked'
```

Property tests use [Hegel](https://hegel.dev). The parsers have fuzz targets
in `fuzz/`, and so has the TCP connection set: `tcp_framing`, and
`tcp_model_steps`, which is its model test with the steps of a run made
from the fuzzer's bytes; and so has the cache: `cache_request` and
`cache_range` (heads, targets, ranges and conditions), `cache_client` (the
whole cache on the simulator, two clients sending bytes the fuzzer
chooses, its books checked after every call) and `cache_equiv` (reads
through the cache under every consistency mode, with writes through and
around it, evictions, restarts and faults, each answer checked against the
origin's history for the version its mode allows; the same harness runs
seeded in `tests/sim/equiv.rs`), `cache_log` (the disk tier's log
headers, owner pages, records and entries, each read written back byte
for byte), `cache_config` (settings, key and mode files; settings
read are written back by `describe` and read the same) and
`cache_program` (what `longshore-cached` reads of its own: its lines of
the file, each program read described back as lines that read the same,
and its PEM certificates and keys, one block for each that begins, each
exactly its base64). The in-tree object server has `http_server`: the
server on the simulator sent requests the fuzzer writes, with queries,
conditional and range headers and the XML bodies it reads (a batch
delete, tags, a multipart completion), each answer an HTTP status the
server gives, each refusal a document whose code goes with its status,
and each value read back one the request sent; its readers of XML text
and dates are fed the input directly too, and read back what its writer
escapes. The TLS handshake has `tls_handshake`: any bytes as the peer's
half of the handshake, to a server and to a client, with each provider,
which fails with a typed error or keeps waiting, never completes, and
takes and writes only records of the size TLS allows. The other
readers of outside bytes have one each: `http_chunked` (the chunked
decoder, however its bytes are split, against a plain reading of RFC
9112), `s3_fields` (dates, `Content-Range` and SigV4 `Authorization`
values, each read again the same from the form its writer writes),
`s3_files` (credentials and token files, account keys, shard maps),
`sigv4_verify` (a request verified as a server verifies it),
`erase_response` (a batch erase's answer), `dns_resolv_conf` and
`crc_kernels` (every CRC kernel the machine runs against the bit-at-a-time
reference, at any alignment and from any state). They are run with `cargo fuzz` through `scripts/fuzz.sh` (or `make fuzz`):
every target for 60 seconds by default, `--seconds N` and target names as
parameters to change that, `--seconds 0` to only build them. It needs a nightly toolchain
and `cargo install --locked cargo-fuzz`. The Fuzz workflow runs every
target `cargo fuzz list` gives, its list made from `fuzz/Cargo.toml` by a
first job, so a target added there is fuzzed with nothing else to
change; each for a minute on a pull request and for ten on `main` and
every night, keeping each target's corpus between runs and the crashing
input when one fails.

## Trying it against a store


`s3_uring` shows how to drive the library, and it is also the self-test and
the benchmark. Its source is in `crates/longshore-bench/src/bin/s3_uring/`. On a
Linux host:

```sh
export S3_ENDPOINT=s3.us-east-1.amazonaws.com S3_REGION=us-east-1 S3_BUCKET=my-bucket
export S3_ACCESS_KEY=... S3_SECRET_KEY=...
export S3_SESSION_TOKEN=...               # only with temporary keys
export S3_TLS=1                           # HTTPS; omit for plain HTTP
export S3_PATH_STYLE=1                     # bucket in the path: /bucket/key on the endpoint
export S3_FAMILY=prefer6                  # 4 (the default), 6, prefer6 or prefer4
export S3_PREFER_LARGE_SEGMENTS=2         # prefer large-segment addresses, using at least 2

s3_uring selftest                         # store, conditional store, fetch, range, erase
s3_uring put --conns 64 --secs 10         # throughput, 8 MiB objects by default
s3_uring get --conns 64 --secs 10
s3_uring put --conns 128 --threads 4 --cpu 2 --cpu-step 2   # four independent clients, pinned to CPUs 2, 4, 6, 8
s3_uring multipart                        # three 8 MiB parts in parallel, then an abort
s3_uring objects                          # stat, metadata, copy, delimiter listing, batch erase
s3_uring list some/prefix/

exact_s3                                  # put, head and get: what the store honours and returns
```

Without a store of your own, `scripts/self-hosted-s3.sh` starts Ceph's S3
gateway or RustFS in a container and runs the programs against it from a
second container, with the bucket in the path:

```sh
scripts/self-hosted-s3.sh up ceph      # or rustfs
scripts/self-hosted-s3.sh run ceph
scripts/self-hosted-s3.sh down
```

For Google Cloud Storage, set `S3_VENDOR=gcs` and
`S3_ENDPOINT=storage.googleapis.com`, and give `S3_BEARER_TOKEN` in place of
the keys.

The store's own API is low level. The caller owns the event loop, gives the
store registered buffers, submits each operation with a token, and collects
outcomes with `poll`. The simulation tests in `crates/longshore_s3/tests/store/` are
the shortest complete examples.
