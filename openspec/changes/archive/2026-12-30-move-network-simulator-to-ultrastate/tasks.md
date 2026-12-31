This change runs in the `longshore` repository after UltraState's `relocate-network-simulator`
lands on UltraState `main` (it does not wait for `add-cluster-sim-and-io-queue`). It isolates the
UltraState lockfile bump from deleting the relocated simulator code so any drift has one clear
cause.

## 0. Prerequisite and baseline

- [x] 0.1 Confirm UltraState change `relocate-network-simulator` is merged on UltraState `main`
  (`b01470e408bf4a8a0a52d837d1e14eb9b358c790`, PR #1, with `ultrastate_sim` declaring
  `rust-version = "1.89"`).
- [x] 0.2 Branch `move-network-simulator-to-ultrastate` from Longshore `main` and record baseline in
  `comparison.md`: full test list (`-- --list`), `longshore_sim` trace hashes (`sim_traces`,
  `sim_packet`), all exploration state counts and runtimes (`scripts/test-explore.sh`), and all
  planted-bug detections.

## 1. Isolate UltraState lockfile bump

- [x] 1.1 Update `ultrastate_sim` and `ultrastate_sweep` together in workspace root `Cargo.lock`
  and `fuzz/Cargo.lock` (`cargo update -p ultrastate_sim -p ultrastate_sweep`) so both resolve to
  one UltraState `main` commit (`b01470e4`; `fuzz/` updated via `-p ultrastate_sim` since it has
  no `ultrastate_sweep` dependency).
- [x] 1.2 Run the test suite and `scripts/test-explore.sh` before deleting any `longshore_sim`
  code; record any drift from the prior pin gap separately in `comparison.md` (exact match across
  all 23 explorations).

## 2. Relocate `PacketLink` to `ultrastate_sim`

- [x] 2.1 Delete `crates/longshore_sim/src/packet.rs` and
  `crates/longshore_sim/src/packet/link.rs`; re-export `End`, `PacketCounts`, `PacketError`,
  `PacketFaults`, `PacketLink`, and `PacketSizes` from `ultrastate_sim` in
  `crates/longshore_sim/src/lib.rs` (adding a minimal `packet` re-export module if tests import
  `longshore_sim::packet::*`).
- [x] 2.2 Run `cargo test -p longshore_sim --test sim_packet` and confirm identical `trace_hash()`
  values against `comparison.md`.

## 3. Replace duplicated socket/datagram/packet-mark code with `simio/net.rs`

- [x] 3.1 Update `crates/longshore_sim/src/choose.rs` to reuse `ultrastate_sim::Fault` constants
  for the 11 shared network/packet faults, keeping only `COPIED` and `RING_FULL` defined in
  Longshore (with compatibility re-exports on `LongshoreFaults` if needed).
- [x] 3.2 Add thin `crates/longshore_sim/src/simio/net.rs` adapter mirroring `simio/disk.rs`,
  mapping `Op::{Connect, ConnectUnix, ConnectUdp, Accept, Send, SendZc, Recv, RecvNow, Shutdown,
  Close}`, `listen`/`listen_with`/`listen_unix`/`bind_udp`, `route`/`cut` (via `cut_reset`)/`heal`,
  `peer_addr`, and `end_sends` onto `ultrastate_sim::Sockets` and `NetError` onto negated Linux
  errnos (including `ENFILE` and `EAGAIN`).
- [x] 3.3 Delete duplicated `SimSock`, `SockState`, `SimAddr`, `Route`, `cuts`, and `Packets`
  implementations from `simio.rs`, `simio/ops_net.rs`, `simio/ops.rs`, `simio/packets.rs`, and
  `simio/digest.rs`; wire `simio/ops_armed.rs` and `simio/area.rs` to `Sockets`'s six two-phase
  hooks (`accept_into_range`, `recv_state`, `maybe_reset`, `packet_marks_ahead`, `take_rx`, and
  woken-peer reporting on `send`) and include `Sockets::digest` in `Virtual`'s digest.
- [x] 3.4 Wire `OpenFlags::direct`, `Disk::datasync` (for `Op::FileSync { datasync: true }`),
  byte-granular short writes, and mid-file short reads in `simio/disk.rs` and `simio/disk_api.rs`,
  defaulting new fault rates to `0`; audit existing `O_DIRECT` tests (offset, length, buffer
  pointer, `write_gather` per-piece, and `punch` alignment) and directory `datasync` calls, and
  record any adjustments in `comparison.md`.

## 4. Parity verification, packaging, and documentation

- [x] 4.1 Run all 19 `longshore_sim` test targets (`cargo test -p longshore_sim`), including
  `sim_traces`, `sim_sockets`, `sim_packets`, `sim_packet`, `sim_recv_zc`, `sim_send_zc`,
  `sim_armed_faults`, `sim_disk`, `sim_storage`, `sim_digest`, and `sim_faults`.
- [x] 4.2 Run full workspace tests and `scripts/test-explore.sh`; compare against `comparison.md`
  (test names, trace hashes, state counts, timings). *(Stage 4 `--mutants` skipped at user
  request; all 9 planted bugs passed in Stage 0 baseline.)*
- [x] 4.3 Run `scripts/check-package-dev-deps.sh` and `cargo package` verification confirming no
  published crate names `longshore_sim`, `ultrastate_sim`, or `ultrastate_sweep`, confirm via
  `cargo tree` in root and `fuzz/` that `ultrastate_sim` and `ultrastate_sweep` share one commit,
  and verify Rust `1.89` compatibility (`--workspace --lib --bins` and `longshore_sim`;
  `ultrastate_sweep` requiring `1.90` is pre-existing from `41de3234`).
- [x] 4.4 Update `NOTICE`, `crates/longshore_sim/README.md`, `openspec/project.md`, and
  `docs/io.md`; run `cargo fmt --check` and
  `cargo clippy --workspace --all-targets -- -D warnings`.
