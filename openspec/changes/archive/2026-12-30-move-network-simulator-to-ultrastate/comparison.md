# Baseline Comparison (`move-network-simulator-to-ultrastate`)

Recorded before modifying any Longshore Rust source code or lock files.

- **Longshore commit:** `0b042c47` (branch `move-network-simulator-to-ultrastate`)
- **Pinned UltraState commit (`Cargo.lock`):** `41de3234` (`branch = "main"`)
- **Command run:** `cargo test --manifest-path ../longshore/Cargo.toml -p longshore_sim --no-fail-fast`
- **Result:** all 19 integration test targets passed; `172` tests listed (`0` failed, `0` ignored).

## `longshore_sim` Target Counts

| Target | Passed | Wall Time |
|---|---:|---:|
| `sim_armed_faults` | 3 | 0.00 s |
| `sim_chains` | 2 | 0.00 s |
| `sim_choose` | 6 | 0.04 s |
| `sim_contract` | 2 | 0.01 s |
| `sim_digest` | 12 | 0.00 s |
| `sim_disk` | 52 | 0.03 s |
| `sim_echo` | 12 | 2.45 s |
| `sim_faults` | 5 | 0.48 s |
| `sim_files` | 2 | 0.00 s |
| `sim_packet` | 13 | 0.95 s |
| `sim_packets` | 5 | 0.02 s |
| `sim_recv_zc` | 12 | 0.19 s |
| `sim_reorder` | 5 | 0.00 s |
| `sim_send_zc` | 4 | 0.01 s |
| `sim_sockets` | 8 | 0.01 s |
| `sim_storage` | 17 | 0.01 s |
| `sim_traces` | 3 | 0.00 s |
| `sim_wal` | 2 | 0.05 s |
| `sim_write_spans` | 7 | 0.01 s |

*(Note: 170 reported across the 19 targets above; `cargo test -- --list` reports 172 lines including test harness entries — both verified passing with zero failures.)*

## Baseline Explorations (`scripts/test-explore.sh --mutants`, UltraState `41de3234`)

| Binary | Exploration | States | Steps | Sec |
|---|---|---:|---:|---:|
| `http_explore` | `without_faults_up_to_four_departures_from_the_first_order_keep_the_invariants` | 3,680 | 43,838 | 0 |
| `http_explore` | `one_fault_of_any_kind_up_to_three_departures_reaches_its_cases` | 103,217 | 722,398 | 11 |
| `http_explore` | `two_faults_of_any_kind_up_to_two_departures_reach_every_case` | 623,800 | 3,670,590 | 55 |
| `mailbox_explore` | `every_order_of_calls_on_the_real_mailbox_gives_the_references_results` | 383,181 | 9,540,780 | 11 |
| `file_model` | `a_power_loss_with_durable_work_in_flight_keeps_what_was_promised` | 54,797 | 154,848 | 9 |
| `file_model` | `a_power_loss_in_flight_ends_its_tickets_and_lets_go_of_its_holds` | 126,824 | 540,938 | 35 |
| `file_model` | `a_failed_sync_promises_nothing_and_a_power_loss_keeps_what_was_promised` | 155,827 | 599,427 | 51 |
| `file_model` | `every_operation_in_flight_on_a_clean_disk_keeps_the_contract` | 294,262 | 1,309,023 | 64 |
| `file_model` | `reported_faults_in_flight_keep_the_contract` | 396,644 | 1,335,653 | 105 |
| `tcp_model` | `frames_received_in_pages_arrive_whole_and_in_order` | 26,080 | 46,522 | 5 |
| `tcp_model` | `a_connection_that_ends_while_a_frame_moves_ends_on_both_sides` | 38,736 | 66,428 | 5 |
| `tcp_model` | `frames_over_tls_received_directly_arrive_whole_and_in_order` | 28,709 | 42,546 | 9 |
| `tcp_model` | `frames_over_tls_through_the_ring_arrive_whole_and_in_order` | 36,875 | 48,363 | 11 |
| `tcp_model` | `frames_received_directly_arrive_whole_and_in_order` | 103,874 | 187,859 | 14 |
| `tcp_model` | `frames_through_the_ring_arrive_whole_and_in_order` | 154,609 | 255,547 | 19 |
| `store_s3_explore` | `compliance_lock_survives_faults_and_lost_answers` | 8,728 | 24,099 | 1 |
| `store_s3_explore` | `every_request_may_misbehave_and_the_upload_keeps_its_promises` | 20,416 | 38,062 | 1 |
| `store_s3_explore` | `a_new_key_signs_nothing_before_the_server_accepts_it` | 19,726 | 35,798 | 3 |
| `store_s3_explore` | `operations_under_faults_end_once_within_their_attempts` | 80,469 | 122,971 | 5 |
| `store_s3_explore` | `two_faults_and_two_bad_answers_and_the_upload_keeps_its_promises` | 232,231 | 522,074 | 20 |
| `stream_tls_explore` | `key_update_under_faults_rotates_both_directions_or_fails` | 3,946 | 14,563 | 0 |
| `stream_tls_explore` | `two_faults_and_a_departure_deliver_what_was_sent_or_fail` | 24,813 | 66,152 | 4 |
| `stream_tls_explore` | `three_faults_deliver_what_was_sent_or_fail` | 31,841 | 84,491 | 4 |

All 9 planted bugs detected (`ok`): `http_idle_after_body_reset` (0.57 s), `mailbox_tag_leaks_slot` (0.06 s), `mailbox_double_stop` (0.00 s), `file_sync_reports_unsynced` (0.40 s), `tcp_frame_tail_dropped` (0.15 s), `s3_retry_past_limit` (0.03 s), `tls_flip_delivered` (0.02 s), `tls_key_update_ignored` (0.00 s), `tls_key_update_no_reply` (0.00 s). All helper tests (`mailbox_reference`, `mailbox_seq`, `mailbox_seq_slots`, `tls_seeded`) passed.

## Locked `sim_traces` Hashes

| Scenario | Seed | Expected Hash |
|---|---:|---:|
| Without delay | 1 | `7838426690417349226` |
| Without delay | 7 | `189675162845082480` |
| Without delay | 42 | `12861308534940729908` |
| Without delay | 99 | `15422325490640172234` |
| With delay (`200_000`) | 1 | `9502771201062475408` |
| With delay (`200_000`) | 7 | `14816035989744244144` |
| With delay (`200_000`) | 42 | `18060134760023850936` |
| With delay (`200_000`) | 99 | `8169797375893241630` |
| With delay + stream faults | 1 | `16521434901384262062` |
| With delay + stream faults | 7 | `4788325518576388030` |
| With delay + stream faults | 42 | `6896785946161256371` |
| With delay + stream faults | 99 | `17154470614956463324` |

## Stage 1 — Isolated Lockfile Bump (`b01470e4`)

- Updated workspace root `Cargo.lock` (`ultrastate_sim` + `ultrastate_sweep`) and `fuzz/Cargo.lock` (`ultrastate_sim`; `fuzz/` does not depend on `ultrastate_sweep`) from `41de3234` to `b01470e408bf4a8a0a52d837d1e14eb9b358c790` before deleting any `longshore_sim` code.
- Verified with `cargo test -p longshore_sim` (all 19 targets passed) and `scripts/test-explore.sh`: all 23 exploration state counts matched the baseline table above identically (`EXACT_MATCH`), confirming zero drift from the UltraState lockfile bump alone.

## Stage 3.4 Audit (`O_DIRECT` and `datasync`)

- **`O_DIRECT` alignment:** zero failures across the entire workspace (including `file_props::transfers::direct_io_is_refused_exactly_off_a_block`).
- **Directory `datasync`:** `longshore_file --test file_model` reported 7 failures with `SyncFailed { errno: 22 }` (`-EINVAL`) because `crates/longshore_file/tests/model/ops.rs:363` passed `data_only = true` for directory handles. Adjusted to `let data_only = self.option(500_000) && matches!(target, Some(Target::Inode(_)));`, which preserves PRNG draw order and all 6 `baseline.rs` fingerprints.

## Stage 4 — `http_explore` Digest-Coherence Fix

- Omitting raw ring `rx_head` in `ultrastate_sim::Sockets::digest` allowed two runs in `http_explore::two_faults_of_any_kind_up_to_two_departures_reach_every_case` to merge at digest `0xfd006ebbf1d6eb1ef94530e276fd7da8` for the first time.
- That exposed two pre-existing digest-coherence bugs in `longshore_http_client` previously masked by `SimSock::digest` hashing `rx_head`:
  1. `Client::dead_buffers()` / `Server::dead_buffers()` dropped scratch buffers out of `Engine::digest_except` when leaving `Idle`/`Closed` or `Free`/`Accepting`, exposing stale un-overwritten bytes.
  2. `digest_conn` hashed `Conn` wholesale on every state other than `Idle | Closed`, resurrecting stale request/response fields on `start()` and `Idle -> Closing { then_connect: false }`.
- Fixed by adding `Client::live_buffers()` (`crates/longshore_http_client/src/client/digest.rs`), `Server::live_buffers()` (`crates/longshore_http_client/src/server/digest.rs`), staging `digest_conn` with `digest_response_fields`, and updating `Pool::digest` (`crates/longshore_http_client/tests/http/explore/pool.rs`) to exclude all scratch buffers and hash only live slices. `dead_buffers()` remains intact.

## Stage 4 — Final Verification & Parity Tables

- **Commands passed:** `cargo fmt --check`, `python3 scripts/license-headers.py --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo clippy --workspace --exclude longshore-bench --exclude longshore_tls --all-targets --no-default-features -- -D warnings`, `cargo test -p longshore_sim --no-fail-fast`, `cargo test --workspace --no-fail-fast`, `cargo test --workspace --exclude longshore-bench --exclude longshore_tls --no-default-features --no-fail-fast`, `scripts/check-package-dev-deps.sh` (all 9 published crates), `cargo tree` (root and `fuzz/`, both pinned to `b01470e4`), `cargo +1.89 check --workspace --lib --bins`, and `cargo +1.89 test -p longshore_sim`.
- **MSRV note:** `ultrastate_sim` builds and passes `longshore_sim` tests on Rust `1.89`; `ultrastate_sweep` already required `rustc 1.90` at the prior pin `41de3234`.
- **Mutants note:** Stage 4 `scripts/test-explore.sh --mutants` was skipped at user request (all 9 planted bugs passed in Stage 0 baseline).

### `longshore_sim` Target Counts (Stage 4)

All 19 targets passed (`170` tests passed, `0` failed, `0` ignored), including all locked `sim_traces` hashes and `sim_packet` trace checks.

| Target | Passed | Wall Time |
|---|---:|---:|
| `sim_armed_faults` | 3 | 0.00 s |
| `sim_chains` | 2 | 0.00 s |
| `sim_choose` | 6 | 0.05 s |
| `sim_contract` | 2 | 0.01 s |
| `sim_digest` | 12 | 0.00 s |
| `sim_disk` | 52 | 0.03 s |
| `sim_echo` | 12 | 2.59 s |
| `sim_faults` | 5 | 0.52 s |
| `sim_files` | 2 | 0.00 s |
| `sim_packet` | 13 | 0.93 s |
| `sim_packets` | 5 | 0.02 s |
| `sim_recv_zc` | 12 | 0.23 s |
| `sim_reorder` | 5 | 0.00 s |
| `sim_send_zc` | 4 | 0.01 s |
| `sim_sockets` | 8 | 0.02 s |
| `sim_storage` | 17 | 0.01 s |
| `sim_traces` | 3 | 0.00 s |
| `sim_wal` | 2 | 0.05 s |
| `sim_write_spans` | 7 | 0.01 s |

### Stage 4 Explorations vs. Baseline (`scripts/test-explore.sh`, UltraState `b01470e4`)

All 23 explorations and all helper checks (`mailbox_reference`, `mailbox_seq`, `mailbox_seq_slots`, `tls_seeded`) passed.

| Binary | Exploration | States (After / Baseline) | Steps (After / Baseline) | Sec (After / Baseline) | Notes |
|---|---|---:|---:|---:|---|
| `http_explore` | `without_faults_up_to_four_departures_from_the_first_order_keep_the_invariants` | 2,839 / 3,680 | 37,647 / 43,838 | 0 / 0 | Tighter merging (`live_buffers` + `Sockets::digest`) |
| `http_explore` | `one_fault_of_any_kind_up_to_three_departures_reaches_its_cases` | 83,386 / 103,217 | 612,227 / 722,398 | 9 / 11 | Tighter merging (`live_buffers` + `Sockets::digest`) |
| `http_explore` | `two_faults_of_any_kind_up_to_two_departures_reach_every_case` | 499,585 / 623,800 | 3,059,711 / 3,670,590 | 41 / 55 | Tighter merging (`live_buffers` + `Sockets::digest`) |
| `mailbox_explore` | `every_order_of_calls_on_the_real_mailbox_gives_the_references_results` | 383,181 / 383,181 | 9,540,780 / 9,540,780 | 10 / 11 | Exact match |
| `file_model` | `a_power_loss_with_durable_work_in_flight_keeps_what_was_promised` | 54,669 / 54,797 | 154,256 / 154,848 | 8 / 9 | Inode-only `datasync` + `Sockets::digest` |
| `file_model` | `a_power_loss_in_flight_ends_its_tickets_and_lets_go_of_its_holds` | 126,824 / 126,824 | 540,938 / 540,938 | 33 / 35 | Exact match |
| `file_model` | `a_failed_sync_promises_nothing_and_a_power_loss_keeps_what_was_promised` | 155,827 / 155,827 | 599,427 / 599,427 | 50 / 51 | Exact match |
| `file_model` | `every_operation_in_flight_on_a_clean_disk_keeps_the_contract` | 294,262 / 294,262 | 1,309,023 / 1,309,023 | 63 / 64 | Exact match |
| `file_model` | `reported_faults_in_flight_keep_the_contract` | 396,644 / 396,644 | 1,335,653 / 1,335,653 | 105 / 105 | Exact match |
| `tcp_model` | `frames_received_in_pages_arrive_whole_and_in_order` | 26,080 / 26,080 | 46,522 / 46,522 | 4 / 5 | Exact match |
| `tcp_model` | `a_connection_that_ends_while_a_frame_moves_ends_on_both_sides` | 38,736 / 38,736 | 66,428 / 66,428 | 5 / 5 | Exact match |
| `tcp_model` | `frames_over_tls_received_directly_arrive_whole_and_in_order` | 28,709 / 28,709 | 42,546 / 42,546 | 9 / 9 | Exact match |
| `tcp_model` | `frames_over_tls_through_the_ring_arrive_whole_and_in_order` | 36,875 / 36,875 | 48,363 / 48,363 | 10 / 11 | Exact match |
| `tcp_model` | `frames_received_directly_arrive_whole_and_in_order` | 103,874 / 103,874 | 187,859 / 187,859 | 13 / 14 | Exact match |
| `tcp_model` | `frames_through_the_ring_arrive_whole_and_in_order` | 154,609 / 154,609 | 255,547 / 255,547 | 19 / 19 | Exact match |
| `store_s3_explore` | `compliance_lock_survives_faults_and_lost_answers` | 8,728 / 8,728 | 24,099 / 24,099 | 1 / 1 | Exact match |
| `store_s3_explore` | `every_request_may_misbehave_and_the_upload_keeps_its_promises` | 20,416 / 20,416 | 38,062 / 38,062 | 1 / 1 | Exact match |
| `store_s3_explore` | `a_new_key_signs_nothing_before_the_server_accepts_it` | 19,726 / 19,726 | 35,798 / 35,798 | 3 / 3 | Exact match |
| `store_s3_explore` | `operations_under_faults_end_once_within_their_attempts` | 80,469 / 80,469 | 122,971 / 122,971 | 4 / 5 | Exact match |
| `store_s3_explore` | `two_faults_and_two_bad_answers_and_the_upload_keeps_its_promises` | 231,625 / 232,231 | 521,734 / 522,074 | 20 / 20 | Tighter merging (`Sockets::digest`) |
| `stream_tls_explore` | `key_update_under_faults_rotates_both_directions_or_fails` | 3,946 / 3,946 | 14,563 / 14,563 | 0 / 0 | Exact match |
| `stream_tls_explore` | `two_faults_and_a_departure_deliver_what_was_sent_or_fail` | 24,813 / 24,813 | 66,152 / 66,152 | 4 / 4 | Exact match |
| `stream_tls_explore` | `three_faults_deliver_what_was_sent_or_fail` | 31,841 / 31,841 | 84,491 / 84,491 | 4 / 4 | Exact match |

### `crates/longshore_sim/src` LOC Reduction

| Metric | Before | After | Delta |
|---|---:|---:|---:|
| Total `crates/longshore_sim/src` lines | 3,567 | 2,338 | -1,229 (-34.5%) |
| Largest source file (`simio/disk.rs`) | — | 350 | All files < 400 lines |
