# Change: Relocate `PacketLink` and plain socket simulation to `ultrastate_sim`

## Why
The archived change
[2026-12-18-remove-sim-feature](../archive/2026-12-18-remove-sim-feature/proposal.md) moved the
simulated disk and chooser into UltraState's `ultrastate_sim` crate, leaving `PacketLink` (559
lines, zero `longshore_common` types) and plain stream/datagram socket mechanics (~1,100–1,200
lines) duplicated inside `longshore_sim`.

UltraState's complementary change `complete-simulator-transition` moves `PacketLink`, the 11
shared network/packet `Fault` constants, and the plain-call socket/datagram/route/cut/packet-mark
state machine into `ultrastate_sim`, adds the four remaining disk extensions (`Files` needs
byte-granular short writes, mid-file short reads, `O_DIRECT` alignment checks, and `datasync`),
and adds multi-machine clocks and silent partitions. Removing the relocated code from
`longshore_sim` leaves one shared simulator with no duplication while keeping Longshore's `Io`,
`Engine`, `World`, zero-copy `Area`, and armed operations inside `longshore_sim`.

## What Changes
- **Advance UltraState pins together:** update `ultrastate_sim` and `ultrastate_sweep` in root
  `Cargo.lock` and `fuzz/Cargo.lock` as an isolated step before removing any `longshore_sim` code,
  so both continue resolving to one UltraState `main` commit (per `model-checking`).
- **Remove relocated `PacketLink`:** delete `crates/longshore_sim/src/packet.rs` and
  `crates/longshore_sim/src/packet/link.rs`, and re-export `End`, `PacketCounts`, `PacketError`,
  `PacketFaults`, `PacketLink`, and `PacketSizes` from `ultrastate_sim` so `longshore_sim`'s
  public API is unchanged.
- **Remove duplicated socket/datagram/packet-mark core:** delete `SimSock`, `SockState`,
  `SimAddr`, `Route`, `cuts`, and `Packets` state machines from `crates/longshore_sim/src/simio.rs`,
  `simio/ops_net.rs`, `simio/ops.rs`, `simio/packets.rs`, `simio/faults.rs`, and `simio/digest.rs`.
- **Shrink `LongshoreFaults`:** reuse `ultrastate_sim::Fault` constants for the 11 shared network
  and packet faults (`CONNECT_REFUSED`, `RESET`, `SHORT_SEND`, `PARTIAL_RECV`, `DELAY`, `UDP_DROP`,
  `REORDER`, `LOSS`, `DUPLICATE`, `POWER_LOSS`, `PLACED`), keeping only Longshore-specific `COPIED`
  and `RING_FULL` defined in `longshore_sim`.
- **Add thin `simio/net.rs` adapter:** mirror `simio/disk.rs` (~250–350 lines) to translate
  Longshore `Op` variants, `Limits`/`BufId` pool slices, `Sock`, and Linux errnos onto
  `ultrastate_sim::Sockets`, forwarding `cut` to `cut_reset` (and optionally exposing `cut_silent`).
- **Wire new `Disk` capabilities:** pass `OpenFlags::direct` and `data_only` syncs (`datasync`)
  through `simio/disk.rs` and `simio/disk_api.rs`, keeping byte-granular short writes and mid-file
  short reads at rate `0` by default so existing trace hashes stay unchanged.
- **Retain Longshore-specific runtime plumbing:** keep `SimIo`, `handed_on.rs`, `Engine`/`World`
  wiring, `area.rs`, `area_digest.rs`, `ops_armed.rs` (querying packet boundaries from
  `ultrastate_sim::Sockets`), `simio/disk.rs`, `scenario.rs`, and all 19 `longshore_sim` test
  targets.
- **Update docs and credits:** update `NOTICE`, `crates/longshore_sim/README.md`,
  `openspec/project.md`, and `docs/io.md`.

## Impact
- **Affected specs:** `io-backends`, `simulated-disk`
- **Affected files:** `Cargo.lock`, `fuzz/Cargo.lock`, `crates/longshore_sim/src/*`, `NOTICE`,
  `crates/longshore_sim/README.md`, `openspec/project.md`, `docs/io.md`
- **Code delta:** net deletion of ~1,400–1,600 lines in `crates/longshore_sim/src/` after adding
  `simio/net.rs`
- **Compatibility:** no breaking changes to `SimIo`, `PacketLink`, or `Faults` public APIs;
  published crates remain completely free of `longshore_sim`, `ultrastate_sim`, and
  `ultrastate_sweep` (`cargo package` verified via `scripts/check-package-dev-deps.sh`).
- **Prerequisite:** UltraState change `complete-simulator-transition` merged on UltraState `main`.
