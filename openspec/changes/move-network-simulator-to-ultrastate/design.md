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
UltraState `main`, so the lockfile update must be isolated from the code relocation to keep any
regression attributable to a single cause.

## Goals / Non-Goals

**Goals:**
- Delete all duplicated `PacketLink` and plain socket/datagram/route/cut/packet-mark code from
  `longshore_sim`, consuming `ultrastate_sim` instead.
- Preserve `longshore_sim`'s public API (`SimIo`, `PacketLink`, `End`, `PacketSizes`,
  `PacketFaults`, `PacketCounts`, `PacketError`, `Faults`, and `LongshoreFaults`).
- Isolate the `ultrastate_sim`/`ultrastate_sweep` commit bump from the relocation itself.
- Keep `SimIo` trace hashes, exploration state counts, and planted-bug detections equal to the
  baseline (or document every intentional difference in `comparison.md`).
- Keep published crates free of `longshore_sim`, `ultrastate_sim`, and `ultrastate_sweep`.

**Non-Goals:**
- Moving `Engine`, `Op`, `Completion`, `World`, `Limits`/`BufId` pools, `Area`, `ops_armed.rs`,
  `COPIED`/`RING_FULL`, or HTTP/S3/DNS/TLS harnesses to UltraState.
- Adopting UltraState's opt-in `IoQueue` inside `SimIo` (`SimIo` already drives `longshore_common::io::Engine`).
- Changing any existing Longshore protocol crate implementation.
- Updating UltraState itself (done in UltraState's `complete-simulator-transition`).

## File Relocation Table

| `crates/longshore_sim/src/` file | Lines | Action |
|---|---:|---|
| `packet.rs`, `packet/link.rs` | 559 | Deleted; re-exported from `ultrastate_sim` (shim in `src/packet.rs` if callers use `longshore_sim::packet::*`) |
| `choose.rs` (11 shared fault constants) | 71 | Shared constants re-exported from `ultrastate_sim::Fault`; only `COPIED` and `RING_FULL` stay defined here |
| `simio/ops_net.rs`, `simio/packets.rs`, socket core of `simio.rs`, `simio/ops.rs`, `simio/faults.rs`, `simio/digest.rs` | ~1,100–1,200 | Deleted and replaced by thin `simio/net.rs` adapter (~250–350 lines) |
| `simio/disk.rs`, `simio/disk_api.rs` | 467 | Retained; wired to `OpenFlags::direct`, `Disk::datasync`, byte-granular short writes, and mid-file short reads |
| `simio/sim_io.rs`, `simio/sim_io/handed_on.rs`, `simio/world.rs` | 470 | Retained |
| `simio/area.rs`, `simio/area_digest.rs`, `simio/ops_armed.rs` | 560 | Retained; reads packet boundaries from `ultrastate_sim::Sockets` |
| `lib.rs`, `scenario.rs` | 30 | Retained (`lib.rs` adds re-exports from `ultrastate_sim`) |

## Decisions

### D1. Public API preservation for `longshore_sim`
Re-export `ultrastate_sim::{End, PacketCounts, PacketError, PacketFaults, PacketLink, PacketSizes}`
at the root of `longshore_sim` and under `longshore_sim::packet` (if tests import that path).
Keep `Faults` and all `SimIo` methods (`cut`, `heal`, `route`, `set_path_limit`, `route_connects`,
`bind_udp`, `last_packets`, etc.) unchanged so downstream tests across Longshore require minimal
or zero import edits.

### D2. Thin `simio/net.rs` adapter mirroring `simio/disk.rs`
`simio/net.rs` translates `longshore_common::io::Op` variants (`Connect`, `ConnectUnix`,
`ConnectUdp`, `Accept`, `Send`, `SendZc`, `Recv`, `RecvNow`, `Shutdown`, `Close`), socket setup
calls (`listen`, `listen_with`, `listen_unix`, `bind_udp`), `pool[limits.range(buf, off, len)]`
slices, and `&mut self.rng` (`Chooser`) onto `ultrastate_sim::Sockets`. It maps `NetError` values
to negated Linux errnos (`ECONNREFUSED`, `ECONNRESET`, `EPIPE`, `EAGAIN`, `EBADF`, `ENOTCONN`,
`ENAMETOOLONG`, `EADDRINUSE`). `SimIo::cut` delegates to `Sockets::cut_reset` to preserve immediate
RST behavior; `cut_silent` may be added as an additive test helper.

### D3. `LongshoreFaults` reduction
Reuse `ultrastate_sim::Fault` constants for the 11 shared network/packet faults (`CONNECT_REFUSED`,
`RESET`, `SHORT_SEND`, `PARTIAL_RECV`, `DELAY`, `UDP_DROP`, `REORDER`, `LOSS`, `DUPLICATE`,
`POWER_LOSS`, `PLACED`). Keep only `COPIED` and `RING_FULL` defined in Longshore's
`LongshoreFaults`, re-exporting aliases for the 11 shared constants if needed to avoid churn across
existing test files.

### D4. `Area` and armed zero-copy ops remain in `longshore_sim`
`ops_armed.rs` and `area.rs` continue to manage Longshore's zero-copy receive ring and armed
completions. They read stream packet-boundary metadata from `ultrastate_sim::Sockets`'s boundary
query (`ahead(...)`) instead of maintaining a private `Packets` struct, eliminating duplication
while keeping `Area` completely out of UltraState.

### D5. `Disk` adapter updates
Forward `Op::FileSync { data_only: true }` to `Disk::datasync` and pass
`OpenFlags::direct(f.direct())` once existing Longshore tests that set `O_DIRECT` are audited
against the alignment check (any existing test that passes `O_DIRECT` solely as a no-op flag with
unaligned offsets is fixed or explicitly documented in `comparison.md`). Keep the new
byte-granular short-write and mid-file short-read fault rates at `0` by default so existing seeds
draw identically.

### D6. One UltraState commit across `ultrastate_sim` and `ultrastate_sweep`
Both git dependencies in `Cargo.toml` stay on branch `main`. `cargo update -p ultrastate_sim -p
ultrastate_sweep` runs in both workspace root and `fuzz/` so `Cargo.lock` and `fuzz/Cargo.lock`
resolve both crates to one commit, satisfying `model-checking`'s `One commit of UltraState`
requirement.

### D7. Two-step verification parity gate
1. Record the baseline in `comparison.md` before changing anything: full test list, `sim_traces`
   hashes, all exploration state counts and runtimes (`scripts/test-explore.sh`), and planted-bug
   detections.
2. Perform the lockfile bump in its own step and run verification before deleting any
   `longshore_sim` code, isolating any drift from the 566+ commit gap.
3. Perform `PacketLink` relocation and `simio/net.rs` substitution, then re-verify identical trace
   hashes, state counts, planted bugs, and `cargo package` cleanliness.

## What is shown, and how

| Statement | How |
|---|---|
| No duplicated `PacketLink` or socket core remains in `longshore_sim` | Code review and deletion of `packet/link.rs`, `simio/ops_net.rs`, `simio/packets.rs` |
| Published crates stay free of `longshore_sim`, `ultrastate_sim`, and `ultrastate_sweep` | `scripts/check-package-dev-deps.sh` and `cargo package` |
| `ultrastate_sim` and `ultrastate_sweep` share one commit | `cargo tree` on root and `fuzz/` |
| Existing seeded traces and explorations are unchanged | Comparison against `comparison.md` (`sim_traces`, `sim_packet`, `scripts/test-explore.sh`, planted bugs) |
| Zero-copy `Area` and armed ops remain unaffected | `sim_recv_zc`, `sim_send_zc`, `sim_armed_faults`, `sim_packets` |

## Critical review

| Element or standard | Finding | Met in |
|---|---|---|
| Purpose | Remove duplicated simulator code from `longshore_sim` and share one implementation with UltraState and UltraGraphDB | Proposal, Goals |
| Question | How to relocate the socket/packet core without leaking Longshore's `Engine`/`Area` into UltraState or breaking existing callers? | D1, D2, D4 |
| Information | Verified against `crates/longshore_sim/src` line counts (3,567 LOC), `simio/disk.rs` precedent, and `Cargo.lock` pin gap | Context, File Relocation Table |
| Assumptions | Existing tests opening `O_DIRECT` either use aligned transfers or will be caught during baseline audit; `Sockets` preserves draw order | D5, D7, Risks |
| Concepts | Clean adapter boundary matching `simio/disk.rs`; `cut_reset` vs. `cut_silent` kept explicit | D2, D3 |
| Implications | Net ~1,400–1,600 LOC deleted in `longshore_sim`; single maintenance home for disk and network faults | Proposal, Impact |
| Point of view | Preserves zero-churn public API for Longshore tests and downstream crates (`longshore_s3`, `longshore_tcp`, `longshore_file`, etc.) | D1, D3 |
| Accuracy | Exact file names, 11 shared vs. 2 Longshore-only faults, and `fuzz/Cargo.lock` requirement recorded | Context, D3, D6 |
| Precision | Isolates lockfile jump (step 1) from `PacketLink` move (step 2) and socket adapter swap (step 3) | D7, Tasks |
| Depth | Addresses `O_DIRECT` alignment risk and `Area`'s dependency on packet-boundary queries | D4, D5 |
| Breadth | Covers `longshore_sim`, `fuzz/`, published crates packaging, `NOTICE`, and docs | Impact, Tasks |
| Logic | Mirrors the proven `2026-12-18-remove-sim-feature` disk migration | D2, D6, D7 |
| Fairness | Notes the 566+ commit lockfile jump risk and `O_DIRECT` audit cost explicitly | D5, Risks |

## Risks / Trade-offs
- **566+ commit jump in `ultrastate_sim` / `ultrastate_sweep`:** unrelated changes since Longshore's
  last pin could alter compilation or exploration timings. → Isolated in task group 1 before
  deleting any `longshore_sim` code.
- **`O_DIRECT` alignment enforcement:** existing tests that passed `direct` while `ultrastate_sim`
  ignored it may start failing with `-EINVAL`. → Audit affected tests explicitly in task 3.4 and
  document any fixes in `comparison.md`.
- **Subtle `Chooser` draw-order change:** breaks `sim_traces` hashes. → Gate on `sim_traces` and
  `sim_packet` immediately after steps 2 and 3.
- **Dependency on UltraState `main`:** requires `complete-simulator-transition` to land on
  UltraState `main` before task group 1 starts.
