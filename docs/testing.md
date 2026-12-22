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

## Mutation testing

`scripts/test-mutants.sh` mutates the readers and validators of bytes from
outside the process, where a mutant is most likely to live on unseen: HTTP
heads and chunked bodies (`longshore_http_client`), DNS messages
(`longshore_dns`), the checksums (`longshore_crc`, but for the kernels of
one architecture), TLS records (`longshore_tls`), the S3 store's answers,
header values, files and signature checks (`longshore_s3`).
`.cargo/mutants.toml` names the files. Each mutant runs against its own
crate's tests. A pull request checks the mutants of the lines it changed in
any of them; a full run is asked for by crate, and narrowed by a pattern
after `--`:

```sh
./scripts/test-mutants.sh                     # over the lines this branch changed
./scripts/test-mutants.sh --full --crate longshore_dns --jobs 6
./scripts/test-mutants.sh --full --crate longshore_http_client --jobs 6 -- --re 'src/chunked'
```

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
- A mutant in `timeout.txt` hung. Everything mutated is bounded, so the
  change removed a bound no test asserts: add the assertion, or the bound.
  In a reader of bytes, a mutant that keeps a loop from moving forward
  (`+= 1` to `*= 1`) hangs every test that reaches the loop: the hang is
  the only thing that can show it, and it is listed with that reason.
- `cargo mutants --list -p <crate>` names every mutant; the name is
  what an exclusion's pattern is matched against.
- After a full run, what was fixed is checked again without another full
  run: the mutants on the lines changed since (`cargo mutants -p
  <crate> --in-diff <diff>`), and the ones that survived or hung,
  by name with their line numbers left out (`--re`). `--re` and the
  exclusions do not reach a mutant that deletes a field of a struct
  expression (cargo-mutants 27.1.0): a run narrowed with `--re` runs every
  such mutant of the crate as well, so narrow it with `--in-diff` too, a
  diff of the lines in question. A mutant's build caps lints at warnings
  (`cap_lints`), so CI's `RUSTFLAGS=-D warnings` does not make a mutant
  that leaves an argument unused unviable. A long full run is cut into
  shares (`--shard K/N`) that machines run side by side.
- Every mutant runs every test, so a slow test is paid for once for each
  mutant: a long sweep is cut into tests that run side by side.

The tool is installed where it runs (`cargo install --locked
cargo-mutants`, 27.1 or later) and no crate depends on it; nothing in the
sources is there for its sake.

Property tests use [Hegel](https://hegel.dev). The parsers have fuzz targets
in `fuzz/`, and so has the TCP connection set: `tcp_framing`, and
`tcp_model_steps`, which is its model test with the steps of a run made
from the fuzzer's bytes. The in-tree object server has `http_server`: the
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
