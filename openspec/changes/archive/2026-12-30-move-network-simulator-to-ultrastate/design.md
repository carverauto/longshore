## Context
After [2026-12-18-remove-sim-feature](../archive/2026-12-18-remove-sim-feature/proposal.md),
`crates/longshore_sim` (3,567 lines across 19 `src/` files + 4,737 lines of tests) already adapts
`ultrastate_sim::Disk` in `simio/disk.rs` (343 lines) and uses `ultrastate_sim::Chooser`, while
retaining:

- `packet.rs` + `packet/link.rs` (559 lines): zero `longshore_common` dependencies (only
  `Chooser`, `Fault`, and `Kind`).
- Socket, datagram, route, cut, packet-mark, and network-fault logic (~1,100–1,200 lines).
- Longshore-specific runtime plumbing (~1,800 lines): `SimIo`, `handed_on.rs`, `Virtual`/`World`
  for `longshore_common::io::Engine`, `area.rs`, `area_digest.rs`, `ops_armed.rs`, `disk.rs`,
  `disk_api.rs`, and `scenario.rs`.

Longshore's `Cargo.lock` currently pins `ultrastate_sim` and `ultrastate_sweep` 566+ commits behind
UltraState `main`, and Longshore's workspace promises `rust-version = "1.89"`. UltraState's
`relocate-network-simulator` pins `ultrastate_sim` to `rust-version = "1.89"` and ships the exact
primitives needed here without waiting on `add-cluster-sim-and-io-queue`.

## Goals / Non-Goals

**Goals:**
- Delete all duplicated `PacketLink` and plain socket/datagram/route/cut/packet-mark code from
  `longshore_sim`, consuming `ultrastate_sim` instead.
- Preserve `longshore_sim`'s public API (`SimIo`, `PacketLink`, `End`, `PacketSizes`,
  `PacketFaults`, `PacketCounts`, `PacketError`, `Faults`, and `LongshoreFaults`).
- Isolate the `ultrastate_sim`/`ultrastate_sweep` commit bump from the relocation itself.
- Preserve exact `sim_traces`, `sim_packet`, `sim_recv_zc`, `sim_send_zc`, `sim_armed_faults`,
  exploration state counts, and planted-bug detections (or record any intentional `O_DIRECT` /
  `datasync` difference in `comparison.md`).
- Keep published crates free of `longshore_sim`, `ultrastate_sim`, and `ultrastate_sweep`.

**Non-Goals:**
- Moving `Engine`, `Op`, `Completion`, `World`, `Limits`/`BufId` pools, `Area`, `ops_armed.rs`,
  `COPIED`/`RING_FULL`, or HTTP/S3/DNS/TLS harnesses to UltraState.
- Consuming `Clock`, `Machine`, `Cluster`, `ScriptedPeer`, or `IoQueue` from UltraState's
  separate `add-cluster-sim-and-io-queue` change.
- Changing any existing Longshore protocol crate implementation.

## File Relocation Table

| `crates/longshore_sim/src/` file | Lines | Action |
|---|---:|---|
| `packet.rs`, `packet/link.rs` | 559 | Deleted; re-exported from `ultrastate_sim` (shim in `src/packet.rs` if callers use `longshore_sim::packet::*`) |
| `choose.rs` (11 shared fault constants) | 71 | Shared constants re-exported from `ultrastate_sim::Fault`; only `COPIED` and `RING_FULL` stay defined here |
| `simio/ops_net.rs`, `simio/packets.rs`, socket core of `simio.rs`, `simio/ops.rs`, `simio/faults.rs`, `simio/digest.rs` | ~1,100–1,200 | Deleted and replaced by thin `simio/net.rs` adapter (~250–350 lines) |
| `simio/disk.rs`, `simio/disk_api.rs` | 467 | Retained; wired to `OpenFlags::direct`, `Disk::datasync`, byte-granular short writes, and mid-file short reads |
| `simio/sim_io.rs`, `simio/sim_io/handed_on.rs`, `simio/world.rs` | 470 | Retained |
| `simio/area.rs`, `simio/area_digest.rs`, `simio/ops_armed.rs` | 560 | Retained; consumes the 6 two-phase hooks on `ultrastate_sim::Sockets` (D4) |
| `lib.rs`, `scenario.rs` | 30 | Retained (`lib.rs` adds re-exports from `ultrastate_sim`) |

## Decisions

### D1. Public API preservation for `longshore_sim`
Re-export `ultrastate_sim::{End, PacketCounts, PacketError, PacketFaults, PacketLink, PacketSizes}`
at the root of `longshore_sim` and under `longshore_sim::packet` (if tests import that path).
Keep `Faults` and all `SimIo` methods (`cut`, `heal`, `route`, `set_path_limit`, `route_connects`,
`bind_udp`, `last_packets`, etc.) unchanged so downstream tests across Longshore require minimal
or zero import edits. Note: upstream `PacketCounts` getters take `self` by value rather than `&self`,
so git consumers passing `PacketCounts::sent` directly to `Iterator::map` should use
`|c| c.sent()`.

### D2. Thin `simio/net.rs` adapter mirroring `simio/disk.rs`
`simio/net.rs` translates `longshore_common::io::Op` variants (`Connect`, `ConnectUnix`,
`ConnectUdp`, `Accept`, `Send`, `SendZc`, `Recv`, `RecvNow`, `Shutdown`, `Close`), socket setup
calls (`listen`, `listen_with`, `listen_unix`, `bind_udp`), `pool[limits.range(buf, off, len)]`
slices, and `&mut self.rng` (`Chooser`) onto `ultrastate_sim::Sockets`. It maps `NetError` values
to negated Linux errnos (`ECONNREFUSED`, `ECONNRESET`, `EPIPE`, `EAGAIN`, `EBADF`, `ENFILE`,
`ENOTCONN`, `ENAMETOOLONG`, `EADDRINUSE`). `SimIo::cut` delegates to `Sockets::cut_reset` to
preserve immediate RST behavior; TCP-safe `cut_silent` may be added as an additive test helper.

### D3. `LongshoreFaults` reduction
Reuse `ultrastate_sim::Fault` constants for the 11 shared network/packet faults (`CONNECT_REFUSED`,
`RESET`, `SHORT_SEND`, `PARTIAL_RECV`, `DELAY`, `UDP_DROP`, `REORDER`, `LOSS`, `DUPLICATE`,
`POWER_LOSS`, `PLACED`). Keep only `COPIED` and `RING_FULL` defined in Longshore's
`LongshoreFaults`, re-exporting aliases for the 11 shared constants if needed to avoid churn across
existing test files.

### D4. Two-phase hooks keep `Area` and `ops_armed.rs` in `longshore_sim` with exact draw order
`ops_armed.rs` and `area.rs` rely on exact `Chooser` draw interleaving that plain `accept`/`send`/
`recv` cannot express:

1. `attempt_accept_armed` scans `accept_start..accept_start + accept_len` and resets the connecting
   client on `-ENFILE`.
2. `attempt_recv_armed` draws `Fault::RESET` **before** checking `ring_free_len == 0` (`-ENOBUFS`).
3. `attempt_recv_zc` interleaves socket state → `area.silent` → `Fault::RESET` →
   `Fault::RING_FULL` → `wait` → `packets.ahead` → `begun` → `Fault::COPIED` → `area.place` →
   `PARTIAL_RECV` → draining `rx`.
4. `sim_send` calls `area.wake(peer)` whenever bytes are queued onto `peer`.

Both modules call `ultrastate_sim::Sockets`'s six low-level hooks (`accept_into_range`,
`recv_state`, `maybe_reset`, `packet_marks_ahead`, `take_rx`, and woken-peer reporting on `send`),
eliminating duplicated socket state while keeping `Area` completely out of UltraState.

### D5. `Disk` adapter updates (`OpenFlags::direct`, `datasync`, short transfers)
- Forward `Op::FileSync { datasync: true }` to `Disk::datasync` (returning `-EINVAL` on directory
  handles; on regular files `Disk` tracks no timestamps/mode/xattrs, so durable state matches
  `Disk::sync`).
- Pass `OpenFlags::direct(f.direct())`: `ultrastate_sim::Disk` enforces `sector_size` alignment of
  `file_off`, `len`, and buffer pointer (`buf` + `off`) on `read`/`write`, per-piece length and
  pointer alignment on `write_gather`, and `file_off`/`len` alignment on `punch` (matching
  `longshore_common/src/io/contract_files/refusals.rs`). Audit any existing test that passes
  `direct` with unaligned buffers or offsets and document adjustments in `comparison.md`.
- Keep `byte_short_write` and `short_read` rates at `0` by default so existing seeds draw
  identically (and note that intra-sector byte-granular short writes are disabled on `direct`
  handles).

### D6. One UltraState commit and MSRV (`1.89` for `ultrastate_sim`, `1.90` for `ultrastate_sweep`)
Both git dependencies in `Cargo.toml` stay on branch `main`. `cargo update -p ultrastate_sim -p
ultrastate_sweep` runs in both workspace root and `fuzz/` so `Cargo.lock` and `fuzz/Cargo.lock`
resolve both crates to one commit, satisfying `model-checking`'s `One commit of UltraState`
requirement. `ultrastate_sim` declares `rust-version = "1.89"` (preserving Longshore's workspace
library/bin MSRV), while `ultrastate_sweep` inherits `rust-version = "1.90"` from the UltraState
workspace (pre-existing; contributors running explorations need Rust `1.90`).

### D7. Two-step verification parity gate
1. Record the baseline in `comparison.md` before changing anything: full test list, `sim_traces`
   hashes, `sim_packet` hashes, all exploration state counts and runtimes
   (`scripts/test-explore.sh`), and planted-bug detections.
2. Perform the lockfile bump in its own step and verify before deleting any `longshore_sim` code,
   isolating any drift from the 566+ commit gap.
3. Perform `PacketLink` relocation and `simio/net.rs` substitution, then re-verify identical trace
   hashes, state counts, planted bugs, and `cargo package` cleanliness.

## What is shown, and how

| Statement | How |
|---|---|
| No duplicated `PacketLink` or socket core remains in `longshore_sim` | Code review and deletion of `packet/link.rs`, `simio/ops_net.rs`, `simio/packets.rs` |
| Published crates stay free of `longshore_sim`, `ultrastate_sim`, and `ultrastate_sweep` | `scripts/check-package-dev-deps.sh` and `cargo package` |
| `ultrastate_sim` and `ultrastate_sweep` share one commit and build on Rust `1.89` | `cargo tree` on root and `fuzz/`; Rust `1.89` build check |
| Existing seeded traces and explorations are unchanged | Comparison against `comparison.md` (`sim_traces`, `sim_packet`, `scripts/test-explore.sh`, planted bugs) |
| Zero-copy `Area` and armed ops preserve exact draw order | `sim_recv_zc`, `sim_send_zc`, `sim_armed_faults`, `sim_packets` |

## Critical review

Evaluated candidly against Paul and Elder's *Miniature Guide to Critical Thinking*:

| Element or standard | Candid assessment / weakness surfaced | Resolution or accepted trade-off |
|---|---|---|
| Depth (armed/ZC coupling) | Earlier draft overlooked `ops_armed.rs`/`area.rs` draw-order coupling (`RESET` before `ENOBUFS`, `ENFILE` client-reset, `area.wake`) | Fixed in D4 using the 6 narrow hooks from `relocate-network-simulator` |
| Accuracy (`Op::FileSync` field & `direct`) | Earlier draft misnamed `data_only` (actual field is `datasync`) and missed buffer-pointer, `write_gather` per-piece, and `punch` alignment checks | Fixed in D5 against `op.rs` and `contract_files/refusals.rs` |
| Intellectual honesty (`datasync`) | `ultrastate_sim::Disk` tracks no non-retrieval metadata, so file-level `datasync` differs from `sync` only by refusing directories | Documented explicitly in D5 and `simulated-disk` spec delta |
| Accuracy (MSRV) | Longshore promises `1.89` while UltraState workspace inherits `1.90` | Fixed in D6: `ultrastate_sim` explicitly declares `rust-version = "1.89"` |
| Fairness / Scope | Waiting on `add-cluster-sim-and-io-queue` would stall Longshore deduplication on unused code | Fixed: prerequisite narrowed to `relocate-network-simulator` only |
| Risk (566+ commit lockfile jump) | Unrelated changes in `ultrastate_sweep`/`ultrastate_sim` could alter timings or behavior | Isolated in task group 1 before deleting any `longshore_sim` code |

## Risks / Trade-offs
- **566+ commit jump in `ultrastate_sim` / `ultrastate_sweep`:** isolated in task group 1 before
  deleting any `longshore_sim` code.
- **`O_DIRECT` alignment enforcement:** tests that passed `direct` while `ultrastate_sim` ignored
  it may start returning `-EINVAL` (including unaligned stack buffers). → Audited explicitly in
  task 3.4 and recorded in `comparison.md`.
- **Subtle `Chooser` draw-order change:** breaks `sim_traces` or `sim_recv_zc`. → Gated
  immediately after task groups 2 and 3.
- **UltraState `main` prerequisite:** requires `relocate-network-simulator` to land on UltraState
  `main` before task group 1 starts.
