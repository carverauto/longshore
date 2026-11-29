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
#   scripts/test-explore.sh --full     also the long runs (one fault in any
#                                      order, two faults with three
#                                      departures)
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

explore() { # package, test binary, then test arguments
    package=$1
    binary=$2
    shift 2
    RUSTFLAGS="$explore_flags" cargo test -p "$package" --release \
        --target-dir target/explore --test "$binary" -- --nocapture "$@"
}

explore longshore_common sim_explore
explore longshore_http_client http_explore
explore longshore_mailbox mailbox_reference
explore longshore_mailbox mailbox_explore
explore longshore_mailbox mailbox_seq
explore longshore_mailbox mailbox_seq_slots

if [ "$full" -eq 1 ]; then
    explore longshore_http_client http_explore --ignored --exact \
        one_fault_of_any_kind_in_any_order_reaches_its_cases
    explore longshore_http_client http_explore --ignored --exact \
        two_faults_of_any_kind_up_to_three_departures_reach_every_case
fi

if [ "$mutants" -eq 1 ]; then
    mutant() { # name, package, test binary, test that must find it
        echo "== mutant $1"
        RUSTFLAGS="$explore_flags --cfg longshore_mutant=\"$1\"" \
            cargo test -p "$2" --release --target-dir "target/mutant/$1" \
            --test "$3" -- --nocapture --exact "$4"
    }
    mutant http_idle_after_body_reset longshore_http_client http_explore \
        a_connection_left_idle_after_a_body_fails_is_found
    mutant mailbox_tag_leaks_slot longshore_mailbox mailbox_reference \
        every_order_of_calls_keeps_the_mailboxs_properties
    mutant mailbox_double_stop longshore_mailbox mailbox_explore \
        a_stop_delivered_twice_is_found
fi
