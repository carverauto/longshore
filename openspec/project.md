# Project Context

## Purpose
longshore is an object storage client in Rust built around Linux `io_uring`,
with a portable POSIX readiness backend (`kqueue` on macOS, `epoll` on Linux
hosts without `io_uring`). It moves large amounts of data with little CPU. It
talks to Amazon S3, S3-compatible stores and Google Cloud Storage, and carries
protocols that run straight over TCP, and does file I/O for programs that
keep their own data on disk. It is twelve small crates, and a thirteenth,
`longshore`, that gathers them under one name.

## Tech Stack
- Rust, stable toolchain, edition 2021
- Linux 6.1 or later on x86-64 and AArch64 (`io_uring` through raw system
  calls), plus portable POSIX readiness (`kqueue` on macOS, `epoll` on Linux)
- TLS 1.3 from one of three provider features across `longshore_tls`,
  `longshore_stream`, `longshore_http_client`, `longshore_s3`, and
  `longshore`: `aws-lc` (default, also `tls`: AWS-LC through `aws-lc-sys`
  seals records with no copy), `ring` (ring seals in place), `rustls`
  (rustls's own record layer, allocating per sealed record); `rustls` runs
  every handshake; with several compiled in, `Builder::tls_provider` picks;
  `--no-default-features` excludes `longshore_tls`, `rustls`, and AWS-LC
- `longshore_crc`'s own x86-64 and AArch64 kernels for CRC-64/NVME and CRC-32C
  (zero external dependencies; `crc-fast` is a dev/bench oracle only), `ring`
  for SHA-256 and HMAC
- `ultrastate_graph` (`statechart!`: hierarchical state machines declared once,
  static dispatch, a constant graph of their rows checked at compile time,
  coverage counters, drawings), a git dependency on the repository
  `ultragraphdb/ultrastate`, following its `main` (the commit held in
  `Cargo.lock`); built here as
  `longshore_statechart` by `add-statechart` and moved there on 2026-12-10.
  Only unpublished crates (`longshore_wal`) may depend on it until it is
  published
- `loom` (`--cfg longshore_model`) for concurrency model checking of
  `longshore_mailbox` and `longshore_s3::client`

## Project Conventions

### First principles
Every change is checked against these. A feature that cannot meet them is
either redesigned or left out.

1. One thread drives all I/O from one completion queue (`io_uring` on Linux,
   or the portable `kqueue`/`epoll` engine elsewhere). No locks and no async
   runtime on the data path.
2. Memory is allocated when the backend or client is built (including fixed
   `FileSlot` tables, aligned/ring buffer pools, and preallocated mailbox
   waiters). Nothing allocates on the data path after setup. The tests run
   under an allocator (`alloc_guard`) that aborts if something does; the TLS
   handshake (`rustls`) is the sole exception, and mailbox waiter queues
   grow only if waiting callers exceed `Builder::waiters`.
3. The low-level API and the high-level client's lending path never copy a
   payload body: uploads, file writes/reads, and `ArmedRecv` completions
   transfer directly with caller-accessible registered buffers (with
   `Io::give_back` returning ring buffers without a syscall). The high-level
   client's convenience forms, which take and return byte slices, copy the
   body once into or out of a registered buffer. That copy is by design and
   is documented on those forms.
4. Bodies are never run through a cryptographic hash. Requests are signed
   over the head only.
5. Protocol code does no I/O itself. It is written against the `Io` trait so
   the same code runs on the kernel and in the deterministic simulator.
6. Timers and refresh schedules are chosen by the client, not by servers.
7. A dependency on the data path is adopted only when a benchmark in
   `bench/results/` justifies it.

### Code Style
- `cargo fmt`, and `cargo clippy --workspace --all-targets -- -D warnings`
  with `--all-features` and again with `--no-default-features`
- Files stay under roughly 400 lines; split by responsibility before that
- Tests live in their own files, not inline with the code under test
- Every source file carries the Apache 2.0 header (`scripts/license-headers.py`)

### Architecture Patterns
- Thirteen workspace crates: `longshore_common` (`io`, `sim`), `longshore_crc`
  (`checksum`), `longshore_dns` (`dns`), `longshore_stream` (`stream`),
  `longshore_http_client` (`http`), `longshore_tls` (`tls`, behind the
  default-on `tls` Cargo feature), `longshore_mailbox` (`mailbox`),
  `longshore_s3` (`store`, `crypto`, `client`), `longshore_tcp` (`tcp`:
  `Net`, `KernelTransport`, the shared `check` suites), `longshore_file`
  (`file`: `Files`, a planned set of files and operations with whole
  transfers, ordered sequences and one `FileError`), `longshore_s3_cache`
  (`Cache`, a cache for S3 planned and driven like `Net` and `Files`, with
  a memory and a disk tier, fills raced against a slow origin, consistency
  modes, request verification and a cluster of shards, its self-check
  `check`, and its program `longshore-cached` as a binary of the crate,
  documented in `crates/longshore_s3_cache/docs/`; built by `add-s3-cache`,
  and neither re-exported nor published, `publish = false`, until
  `verify-s3-cache` has measured it on Amazon S3 and run its full mutation
  run), `longshore_wal` (`Logs`, a write-ahead log planned and driven
  like `Files`: logs of entries in a format their user declares, in
  chunks of one pool file, with one sync for every log, a table that is
  the authority on each log's extent, an opening that reports what
  it found and holds what it cannot vouch for, and a log's life a
  machine declared with `statechart!` (`ultrastate_graph`, see Tech Stack); built by `add-wal`, and
  neither re-exported nor published yet, `publish = false`, though
  its explorations pass and it has been measured on a real drive),
  and the `longshore` facade crate that re-exports the others (plus `longshore-bench` for benchmarks
  and real-kernel checks)
- `Engine<W: World>` shares one `Io` contract state machine across
  `Virtual` (`SimIo`) and `Posix` (`PosixIo` via `kqueue` on macOS and
  `epoll` on Linux), alongside raw-syscall `UringIo` on Linux 6.1+
- Fixed-capacity slots for sockets, files (`FileSlot`, `sockets_max +
  files_max`), 4-class registered buffer pools (large, small, block-aligned
  for direct I/O registered in `<= 1 GiB` ranges, and `IORING_REGISTER_PBUF_RING`),
  and operations, sized from `Limits` (`Limits::BASE`) and `Config`
- Operations are submitted with a caller token (`Io::submit`, or linked
  file chains via `Io::submit_chain` / `IOSQE_IO_LINK`), support multishot
  `Op::ArmedAccept` and `Op::ArmedRecv` (`Completion::{more, buf}` +
  `Io::give_back`), `shutdown`-before-`close`, TCP options, and Unix-domain
  stream sockets; protocol state machines deliver outcomes via `poll`
- `longshore_mailbox` provides bounded lock-free `Copy` MPSC queues with
  `Io::waker()`/`Op::AwaitWake` wakeup, atomic `close` vs. `send`, `stop`
  draining, and generic `Pool`/`SlotWaiter`/`CallFuture`/`block_on` used by
  `longshore_s3::client`

### Testing Strategy
- Simulation tests with seeded network fault injection (resets, short writes,
  partial reads, flipped bits, delays) and deterministic trace-hash checks
  for every protocol path
- Simulated disk fault and crash-recovery tests (`DiskFaults`, placed faults by
  submission number, `corrupt_medium_bit`, durable vs. unsynced writes and
  directories, whole-machine `power_loss` with sector-aligned torn writes,
  `process_exit` for a process killed with what it wrote kept, and
  zero-allocation WAL recovery under `alloc_guard`)
- Shared generic `IO: Io` contract, file, chain, and server-networking tests
  across `SimIo`, `PosixIo` (`kqueue`/`epoll`), and `UringIo` (`contract_uring`,
  `file_uring`, `files_uring`, `server_uring`, `tcp_uring`), plus `fault-injection` stale-readiness and
  ring-failure checks (`client_faults`, `uring_faults`)
- Concurrency model checks via `scripts/test-model.sh` (`--cfg longshore_model`
  with `loom` for `longshore_mailbox` `mailbox_model`, `longshore_s3`
  `client_model` and `longshore_s3_cache` `cache_model`); each test records every call and its result, and its
  history must be one a sequential spec can give, judged by stateright's
  linearizability tester (`longshore_explore::history`)
- Exhaustive explorations via `scripts/test-explore.sh` (stateright from the
  fork `marvin-hansen/stateright`, a development dependency only): the
  simulator asks every random decision of a `Chooser`, seeded or scripted,
  and the explorer (`longshore_explore`, an unpublished crate that tests
  name as a development dependency) runs the real code
  for every list of answers within stated bounds on faults, departures from
  the first order of completions and steps, merging states by a digest that
  leaves out what only records history, and auditing each first merge. It
  walks the tree on one thread and one world kept in an arena that the
  binary's global allocator gives it, going back by putting a copy of the
  world in place (copied only where a decision has answers left), so the
  explorations of a binary run side by side, one to a core; a world that
  holds memory C code allocates (AWS-LC's, in a TLS handshake) is replayed
  from the start for each state instead. The
  HTTP pool, the mailbox's reference model and the real mailbox on one
  thread, `Files` (with power losses and placed disk faults), `Net` over
  plain and TLS connections in each receive mode, the S3 store (operations,
  credential rotation, multipart), a TLS `Stream` pair, and the cache
  (serving, eviction against a send in flight, clients hanging up and refusals, its store's tiers and log across kills, planned stops across kills and power losses, its fills against an origin that stalls and resets while an object changes, and each consistency mode with writes through and around it) are explored; a
  deliberate bug for each (`--cfg longshore_mutant`, `--mutants`) must be
  found, and a failing list of answers replays as an ordinary test.
  Explored builds (`--cfg longshore_explore`) compile out diagnostic state
  (counters, traces, packet logs, coverage tables), and every exploration
  also runs in the Linux container, since macOS hides address-dependent
  digests
- TLS explorations handshake with a seeded provider (`longshore_tls`
  feature `seeded-tls`, AWS-LC only: randoms and the X25519 key drawn from
  a sequence per thread); no facade feature forwards it, and CI fails if
  any build of the facade turns it on
- Mutation testing of the cache via `scripts/test-mutants.sh`
  (`cargo-mutants`, a tool installed where it runs and no dependency,
  configured in `.cargo/mutants.toml`): each mutant of `longshore_s3_cache`
  is run against the crate's tests on the simulator; a mutant no test
  catches, or whose tests hang, fails the run unless listed there with a
  reason. The lines a pull request changes on every pull request, in four
  shares side by side, when they have at most sixty mutants (more is
  skipped with a warning on the pull request); every mutant in a full run
  (`--full`, sharded over machines with `--shard`), which
  `verify-s3-cache` holds for the crate as `add-s3-cache` left it. CI runs the explorations in parts
  side by side too (`--part`, `--shard`): all but the cache's, the cache's
  in four shares even by measured time, and the deliberate bugs in four
- Non-TLS verification (`--no-default-features` clippy/tests and `cargo tree`
  ensuring `longshore_tls` and `aws-lc-sys` are excluded) and opaque-box
  E2E tests (`crates/longshore/tests/e2e.rs`)
- Property tests with Hegel for parsers and codecs; fuzz targets in `fuzz/`
- Real-kernel self-checks on Linux (`scripts/test-linux.sh`, failing if no
  host is configured), the cache's among them (`cache_uring`: the cache in
  front of the in-tree S3 server on `io_uring` and on `epoll`) and format/clippy/doc/`scripts/license-headers.py --check`
- A feature that talks to a store is also run against a real store before
  its tasks are marked done, and the result is recorded in `bench/results/`

### Git Workflow
- Feature branches and pull requests; nothing is pushed to `main` directly
- Every pull request goes through the no-mistakes gate

## Domain Context
- S3 request signing is SigV4; Google Cloud Storage uses a bearer token on its
  XML API
- Integrity is CRC-64/NVME on S3 and CRC-32C on Google Cloud Storage

## Important Constraints
- `io_uring` is Linux 6.1+ only (using `<= 6.1` ring features plus
  `IORING_FEAT_NODROP`; `Builder::build` uses `UringIo` on Linux with no
  silent fallback unless `Builder::portable` selects `epoll`). `UringIo`
  requires sufficient `RLIMIT_MEMLOCK` (shared per user across all rings)
  and `RLIMIT_NOFILE >= sockets_max + files_max`. On 6.1, `FileSync`,
  `FileReserve`, `FilePunch`, `FileRename`, `FileUnlink`, `FileMkdir`, and
  creating/emptying `FileOpen` execute on kernel `io-wq` workers; truncate
  and directory listing are intentionally omitted. The one exception to the
  `<= 6.1` features is `longshore_tcp`'s `Rx::ZeroCopy` (io_uring zero-copy
  receive), which needs Linux 7.0 (the flush of returns), `CAP_NET_ADMIN`,
  and a card queue with header and data split; building a backend with a
  receive area refuses, naming what is missing, anywhere else, and the
  other receive modes run on 6.1.
- macOS (`kqueue`) and Linux `Builder::portable` (`epoll`) run on `PosixIo`
  (without zero-copy sends or registered buffers; macOS refuses core pinning
  with `BuildError::Setting` and runs file ops synchronously via `F_NOCACHE`,
  `F_FULLFSYNC`, best-effort `F_PREALLOCATE`, and `F_PUNCHHOLE`). Building
  with `tls(true)` when the `tls` feature is disabled returns
  `BuildError::Setting` naming `tls`. Other platforms build the crate and
  run the simulator, while `Builder::build` returns `BuildError::Unsupported`.
- Not planned: kernel bypass (AF_XDP and a user-space TCP stack; io_uring
  zero-copy receive over the kernel's TCP does better on the large frames
  a database moves, milestones 34 and 35), HTTP/2 (object stores gain
  nothing from it over pooled HTTP/1.1 connections and S3 does not offer it), interactive sign-in flows
  such as SSO, and Azure Blob Storage until an account is available to test
  against.

## External Dependencies
- Amazon S3, S3-compatible stores (tested on Linode Object Storage), Google
  Cloud Storage
- The EC2 instance metadata service and AWS STS, once credential providers land
