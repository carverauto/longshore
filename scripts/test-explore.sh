#!/bin/sh
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

# Runs the explorations: every state of a scenario within its bounds, with
# stateright, on the simulator (crates/longshore_common/tests/explore).
#
#   scripts/test-explore.sh            the explorations and the explorer's
#                                      self-tests
#   scripts/test-explore.sh --mutants  also each deliberate bug, built with
#                                      --cfg longshore_mutant, which its
#                                      exploration must find
#   scripts/test-explore.sh --full     also the long runs (the pool with one
#                                      fault in any order and two faults
#                                      with three departures; the file set
#                                      over more operations, and wide)
#   ... --part rest|cache|mutants      only one part: every exploration but
#                                      the cache's, the cache's, or only the
#                                      deliberate bugs (with --mutants)
#   ... --shard K/N                    with --part cache or mutants: share
#                                      K (from 0, as cargo-mutants counts)
#                                      of N of its tests or its bugs, so
#                                      that CI runs them side by side
#
# In release, and under --cfg longshore_explore, in target/explore: an
# exploration runs its scenario's steps again and again (each step after a
# decision once for each answer, and lists replayed for the merge audit and
# for the shortest failing list), so state kept only for diagnostics
# (counters, the simulator's trace hash and packet log) is compiled out
# rather than kept up on every step (longshore_common::diag). An
# exploration walks its tree on one thread, so a binary's explorations run
# side by side, one to a core. Each mutant is a build of its own, in
# target/mutant. The simulator's own tests (sim_choose, sim_digest), which
# read those diagnostics, run with the workspace tests instead. Runs
# anywhere the simulator does, macOS included.
set -eu
cd "$(dirname "$0")/.."

usage() {
    echo "usage: $0 [--mutants] [--full] [--part rest|cache|mutants] [--shard K/N]" >&2
    exit 2
}
mutants=0
full=0
part=all
shard=0/1
while [ $# -gt 0 ]; do
    case "$1" in
        --mutants) mutants=1 ;;
        --full) full=1 ;;
        --part)
            [ $# -ge 2 ] || usage
            part=$2
            shift
            ;;
        --shard)
            [ $# -ge 2 ] || usage
            shard=$2
            shift
            ;;
        *) usage ;;
    esac
    shift
done
case "$part" in all | rest | cache | mutants) ;; *) usage ;; esac
[ "$part" = mutants ] && mutants=1
shard_k=${shard%/*}
shard_n=${shard#*/}
case "$shard_k$shard_n" in *[!0-9]* | '') usage ;; esac
if [ "$shard_k" -ge "$shard_n" ]; then usage; fi
if [ "$shard" != 0/1 ] && [ "$part" != cache ] && [ "$part" != mutants ]; then
    echo "$0: --shard needs --part cache or --part mutants" >&2
    exit 2
fi

# Whether the I-th item (from 1) of a list falls in this shard: share K
# of N takes items K+1, K+1+N, K+1+2N, ...
mine() {
    [ $((($1 - 1) % shard_n)) -eq "$shard_k" ]
}

explore_flags="${RUSTFLAGS:-} --cfg longshore_explore"

# The features the next package is built with, if any.
FEATURES=

explore() { # package, test binary, then test arguments
    package=$1
    binary=$2
    shift 2
    RUSTFLAGS="$explore_flags" cargo test -p "$package" --release \
        ${FEATURES:+--features "$FEATURES"} \
        --target-dir target/explore --test "$binary" -- --nocapture "$@"
}

# Every exploration but the cache's, and the long runs with --full.
rest() {
    explore longshore_common sim_explore
    explore longshore_http_client http_explore
    explore longshore_mailbox mailbox_reference
    explore longshore_mailbox mailbox_explore
    explore longshore_mailbox mailbox_seq
    explore longshore_mailbox mailbox_seq_slots
    explore longshore_file file_model explored::
    # The write-ahead log: its model's explorations, and a pool's creation.
    explore longshore_wal wal_model explored:: creating::
    # With the seeded handshake, for its explorations over TLS.
    FEATURES=seeded-tls
    explore longshore_tcp tcp_model explored::
    FEATURES=
    explore longshore_s3 store_s3_explore
    # The TLS stream pair needs the seeded handshake.
    FEATURES=seeded-tls,sim
    explore longshore_stream stream_tls_explore scenario::
    FEATURES=
    # Not an exploration: one seed gives the same handshake bytes, which every
    # exploration over TLS relies on.
    cargo test -p longshore_tls --features seeded-tls --test tls_seeded

    if [ "$full" -eq 1 ]; then
        explore longshore_http_client http_explore --ignored --exact \
            one_fault_of_any_kind_in_any_order_reaches_its_cases
        explore longshore_http_client http_explore --ignored --exact \
            two_faults_of_any_kind_up_to_three_departures_reach_every_case
        for long in a_power_loss_with_durable_work_in_flight_over_five_operations \
            durability_over_five_operations durability_with_every_size_and_option \
            every_operation_over_four_steps_on_a_clean_disk; do
            explore longshore_file file_model --ignored --exact "explored::tests::$long"
        done
        explore longshore_s3 store_s3_explore --ignored --exact \
            scenario::tests::three_operations_over_five_calls
        for long in parts_in_either_order_and_the_upload_keeps_its_promises \
            two_faults_and_three_bad_answers_and_the_upload_keeps_its_promises; do
            explore longshore_s3 store_s3_explore --ignored --exact "multipart::tests::$long"
        done
        FEATURES=seeded-tls,sim
        explore longshore_stream stream_tls_explore --ignored --exact \
            scenario::tests::three_faults_and_a_departure_deliver_what_was_sent_or_fail
        FEATURES=
    fi

}

# The cache's explorations, or this shard's share of them. The shares are
# even by the times in scripts/explore-cache-times.txt: the slowest test
# first, each to the share with the least so far; a test not listed there
# weighs 1, so every test runs in exactly one share whatever the times say.
cache() {
    if [ "$shard" = 0/1 ]; then
        explore longshore_s3_cache cache_explore
        return
    fi
    picked=$(RUSTFLAGS="$explore_flags" cargo test -q -p longshore_s3_cache --release \
        --target-dir target/explore --test cache_explore -- --list |
        sed -n 's/: test$//p' |
        awk -v k="$shard_k" -v shares="$shard_n" '
            FNR == NR { if ($0 !~ /^#/ && NF == 2) w[$2] = $1; next }
            { name[++n] = $0; wt[n] = ($0 in w) ? w[$0] : 1; at[n] = n }
            END {
                for (i = 2; i <= n; i++)
                    for (j = i; j > 1; j--) {
                        a = at[j - 1]; b = at[j]
                        if (wt[a] > wt[b] || (wt[a] == wt[b] && name[a] < name[b])) break
                        at[j - 1] = b; at[j] = a
                    }
                for (i = 1; i <= n; i++) {
                    least = 0
                    for (s = 1; s < shares; s++) if (load[s] < load[least]) least = s
                    load[least] += wt[at[i]]
                    if (least == k) print name[at[i]]
                }
            }' scripts/explore-cache-times.txt -)
    echo "== cache explorations, share $shard:" $picked
    # $picked is a list of words, test names with no spaces.
    # shellcheck disable=SC2086
    [ -z "$picked" ] || explore longshore_s3_cache cache_explore --exact $picked
}

case "$part" in
    all) rest && cache ;;
    rest) rest ;;
    cache) cache ;;
    mutants) ;;
esac

if [ "$mutants" -eq 1 ]; then
    # Each bug is a build of its own, so a shard takes every N-th of them.
    nth=0
    mutant() { # name, package, test binary, test that must find it
        nth=$((nth + 1))
        mine "$nth" || return 0
        echo "== mutant $1"
        RUSTFLAGS="$explore_flags --cfg longshore_mutant=\"$1\"" \
            cargo test -p "$2" --release --target-dir "target/mutant/$1" \
            ${FEATURES:+--features "$FEATURES"} \
            --test "$3" -- --nocapture --exact "$4"
    }
    mutant http_idle_after_body_reset longshore_http_client http_explore \
        a_connection_left_idle_after_a_body_fails_is_found
    mutant mailbox_tag_leaks_slot longshore_mailbox mailbox_reference \
        every_order_of_calls_keeps_the_mailboxs_properties
    mutant mailbox_double_stop longshore_mailbox mailbox_explore \
        a_stop_delivered_twice_is_found
    mutant file_sync_reports_unsynced longshore_file file_model \
        explored::tests::a_failed_sync_reported_done_is_found
    # The write-ahead log's, as the requirement *Log explored* lists them.
    # Read on descriptor 3, so that nothing the loop runs (cargo, the test)
    # reads the list from its standard input.
    while read -r bug found <&3; do
        mutant "$bug" longshore_wal wal_model "$found"
    done 3<<'EOF'
wal_flushed_past_durable explored::bugs::flushed_raised_past_an_entry_not_durable_is_found
wal_table_flushed_unsynced explored::bugs::a_table_entry_with_a_flushed_no_barrier_made_durable_is_found
wal_sync_before_tables explored::bugs::a_sync_before_its_table_writes_completed_is_found
wal_barrier_raises_truncated explored::bugs::a_barrier_raising_flushed_of_a_log_truncated_under_it_is_found
wal_walk_past_target explored::bugs::a_restart_reading_beyond_the_target_is_found
wal_tail_without_target explored::bugs::a_tail_taken_without_arriving_at_the_target_is_found
wal_missing_not_held explored::bugs::a_log_with_ops_missing_opened_without_being_held_is_found
wal_held_entry_rewritten explored::bugs::a_held_logs_entry_changed_in_more_than_its_mark_is_found
wal_repair_before_mark explored::bugs::a_repair_of_an_open_log_before_its_mark_is_durable_is_found
wal_open_reports_unsynced explored::bugs::an_opening_that_reports_before_it_has_synced_is_found
wal_truncate_in_flight explored::bugs::a_truncation_with_a_write_in_flight_is_found
wal_append_before_truncated explored::bugs::appends_before_a_truncations_barrier_completed_are_found
wal_dropped_chunk_free explored::bugs::a_dropped_chunk_taken_before_its_barrier_completed_is_found
wal_copy_by_lower_number explored::bugs::a_table_block_chosen_by_the_lower_number_is_found
wal_record_of_another_log explored::bugs::a_record_of_another_log_taken_for_a_logs_own_is_found
wal_hold_lost_on_rewrite explored::bugs::a_hold_lost_when_a_barrier_writes_its_block_is_found
wal_held_takes_others_chunk explored::bugs::a_held_log_repairing_into_another_logs_chunk_is_found
wal_remove_before_record explored::bugs::a_removal_that_does_not_wait_for_a_record_write_is_found
wal_header_before_table creating::tests::the_header_written_before_the_table_is_durable_is_found
wal_append_into_others_chunk explored::bugs::an_append_into_a_chunk_another_log_owns_is_found
wal_target_past_in_flight explored::bugs::a_target_past_a_write_in_flight_is_found
EOF
    mutant tcp_frame_tail_dropped longshore_tcp tcp_model \
        explored::tests::a_frame_put_together_short_of_its_last_byte_is_found
    mutant s3_retry_past_limit longshore_s3 store_s3_explore \
        scenario::tests::an_attempt_past_the_limit_is_found
    mutant cache_short_send_starts_over longshore_s3_cache cache_explore \
        an_answer_sent_again_from_its_start_after_a_short_send_is_found
    mutant cache_stale_write_believed longshore_s3_cache cache_explore \
        a_write_believed_after_its_block_was_dropped_is_found
    mutant cache_log_before_write longshore_s3_cache cache_explore \
        a_block_said_to_the_log_before_it_is_written_is_found
    mutant cache_mark_not_retracted longshore_s3_cache cache_explore \
        a_mark_left_to_stand_while_chunks_are_written_again_is_found
    mutant cache_fill_without_if_match longshore_s3_cache cache_explore \
        fills::a_fill_without_if_match_is_found
    mutant cache_hold_released_early longshore_s3_cache cache_explore \
        serving_evict::tests::a_chunk_let_go_at_a_sends_first_completion_is_found
    mutant cache_write_not_forgotten longshore_s3_cache cache_explore \
        modes::tests::a_path_not_forgotten_before_a_write_is_answered_is_found
    mutant cache_hop_unmarked longshore_s3_cache cache_explore \
        a_relay_that_forgets_its_mark_is_found
    FEATURES=seeded-tls,sim
    mutant tls_flip_delivered longshore_stream stream_tls_explore \
        scenario::tests::a_record_failing_authentication_delivered_is_found
    mutant tls_key_update_ignored longshore_stream stream_tls_explore \
        scenario::tests::an_ignored_key_update_is_found
    mutant tls_key_update_no_reply longshore_stream stream_tls_explore \
        scenario::tests::an_unanswered_key_update_request_is_found
    FEATURES=
fi
