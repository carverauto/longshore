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
#
# In release, and under --cfg longshore_explore, in target/explore: an
# exploration replays its scenario from the start for every state it
# visits, so state kept only for diagnostics (counters, the simulator's
# trace hash and packet log) is compiled out rather than rebuilt on every
# replay (longshore_common::diag). Each mutant is a build of its own, in
# target/mutant. The simulator's own tests (sim_choose, sim_digest), which
# read those diagnostics, run with the workspace tests instead. Runs
# anywhere the simulator does, macOS included.
set -eu
cd "$(dirname "$0")/.."

mutants=0
full=0
for arg in "$@"; do
    case "$arg" in
        --mutants) mutants=1 ;;
        --full) full=1 ;;
        *)
            echo "usage: $0 [--mutants] [--full]" >&2
            exit 2
            ;;
    esac
done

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

explore longshore_common sim_explore
explore longshore_http_client http_explore
explore longshore_mailbox mailbox_reference
explore longshore_mailbox mailbox_explore
explore longshore_mailbox mailbox_seq
explore longshore_mailbox mailbox_seq_slots
explore longshore_file file_model explored::
# With the seeded handshake, for its explorations over TLS.
FEATURES=seeded-tls
explore longshore_tcp tcp_model explored::
FEATURES=
explore longshore_s3 store_s3_explore
explore longshore_s3_cache cache_explore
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

if [ "$mutants" -eq 1 ]; then
    mutant() { # name, package, test binary, test that must find it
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
    FEATURES=
fi
