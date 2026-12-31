# Change: Relocate `PacketLink` and plain socket simulation to `ultrastate_sim`

## Why
The archived change
[2026-12-18-remove-sim-feature](../archive/2026-12-18-remove-sim-feature/proposal.md) moved the
simulated disk and chooser into UltraState's `ultrastate_sim` crate, leaving `PacketLink` (559
lines, zero `longshore_common` types) and plain stream/datagram socket mechanics (~1,100–1,200
lines) duplicated inside `longshore_sim`.

UltraState's focused change `relocate-network-simulator` moves `PacketLink`, the 11 shared
network/packet `Fault` constants, and the plain-call socket/datagram/route/cut/packet-mark state
machine (plus 6 narrow two-phase hooks for `ops_armed.rs` and `area.rs`) into `ultrastate_sim`,
matches Longshore's `rust-version = "1.89"`, and adds the four remaining disk extensions
(opt-in byte-granular short writes, mid-file short reads, `OpenFlags::direct` alignment checks,
and `Disk::datasync`). It does **not** wait on UltraState's separate multi-machine
`add-cluster-sim-and-io-queue` change, unblocking Longshore deduplication immediately.

## What Changes
- **Advance UltraState pins together:** update `ultrastate_sim` and `ultrastate_sweep` in root
  `Cargo.lock` and `fuzz/Cargo.lock` as an isolated step before removing any `longshore_sim` code,
  so both resolve to one UltraState `main` commit (per `model-checking`). `ultrastate_sim`
  declares `rust-version = "1.89"` (matching Longshore's workspace), while `ultrastate_sweep`
  inherits `1.90` from the UltraState workspace (pre-existing; explorations require Rust `1.90`).
- **Remove relocated `PacketLink`:** delete `crates/longshore_sim/src/packet.rs` and
  `crates/longshore_sim/src/packet/link.rs`, and re-export `End`, `PacketCounts`, `PacketError`,
  `PacketFaults`, `PacketLink`, and `PacketSizes` from `ultrastate_sim`. Note: `PacketCounts`
  getters now take `self` by value rather than `&self`, so callers using
  `counts.iter().map(PacketCounts::sent)` must migrate to `counts.iter().map(|c| c.sent())`.
- **Remove duplicated socket/datagram/packet-mark core:** delete `SimSock`, `SockState`,
  `SimAddr`, `Route`, `cuts`, and `Packets` state machines from `crates/longshore_sim/src/simio.rs`,
  `simio/ops_net.rs`, `simio/ops.rs`, `simio/packets.rs`, `simio/faults.rs`, and `simio/digest.rs`.
- **Shrink `LongshoreFaults`:** reuse `ultrastate_sim::Fault` constants for the 11 shared network
  and packet faults (`CONNECT_REFUSED`, `RESET`, `SHORT_SEND`, `PARTIAL_RECV`, `DELAY`, `UDP_DROP`,
  `REORDER`, `LOSS`, `DUPLICATE`, `POWER_LOSS`, `PLACED`), keeping only Longshore-specific `COPIED`
  and `RING_FULL` defined in `longshore_sim`.
- **Add thin `simio/net.rs` adapter:** mirror `simio/disk.rs` (~250–350 lines) to translate
  Longshore `Op` variants, `Limits`/`BufId` pool slices, `Sock`, and Linux errnos onto
  `ultrastate_sim::Sockets`, forwarding `cut` to `cut_reset` (and optionally exposing TCP-safe
  `cut_silent`). Wire `ops_armed.rs` and `area.rs` to `Sockets`'s two-phase hooks
  (`accept_into_range`, `recv_state`, `maybe_reset`, `packet_marks_ahead`, `take_rx`, and
  woken-peer reporting on `send`) to preserve exact draw order.
- **Wire new `Disk` capabilities:** pass `OpenFlags::direct(f.direct())` (enforcing sector
  alignment of file offset, length, and buffer pointer on `read`/`write`, per-piece alignment on
  `write_gather`, and offset/length alignment on `punch`), route `Op::FileSync { datasync: true }`
  to `Disk::datasync` (returning `-EINVAL` on directory handles and documenting the metadata-free
  model), and keep byte-granular short writes and mid-file short reads at rate `0` by default (with
  intra-sector byte-granular short writes disabled on `direct` handles).
- **Retain Longshore-specific runtime plumbing:** keep `SimIo`, `handed_on.rs`, `Engine`/`World`
  wiring, `area.rs`, `area_digest.rs`, `ops_armed.rs`, `simio/disk.rs`, `scenario.rs`, and all 19
  `longshore_sim` test targets.
- **Update docs and credits:** update `NOTICE`, `crates/longshore_sim/README.md`,
  `openspec/project.md`, and `docs/io.md`.

## Impact
- **Affected specs:** `io-backends`, `simulated-disk`
- **Affected files:** `Cargo.lock`, `fuzz/Cargo.lock`, `crates/longshore_sim/src/*`, `NOTICE`,
  `crates/longshore_sim/README.md`, `openspec/project.md`, `docs/io.md`
- **Code delta:** net deletion of ~1,400–1,600 lines in `crates/longshore_sim/src/` after adding
  `simio/net.rs`
- **Compatibility:** minor source break on `PacketCounts` getters (now `self` by value instead of
  `&self`, requiring `map(|c| c.sent())` for iterator method references); `SimIo`, `PacketLink`,
  `Faults`, and `LongshoreFaults` (forwarding the 11 shared constants) remain compatible.
  Published crates remain completely free of `longshore_sim`, `ultrastate_sim`, and
  `ultrastate_sweep` (`cargo package` verified via `scripts/check-package-dev-deps.sh`).
- **Prerequisite:** UltraState change `relocate-network-simulator` merged on UltraState `main`
  (independent of `add-cluster-sim-and-io-queue`).
