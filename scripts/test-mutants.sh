#!/bin/sh
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

# Mutation testing with cargo-mutants: each mutant is one small change to
# the code (a comparison turned round, a function's body replaced by a
# constant), built and run against its crate's tests. A mutant no test
# catches, and one whose tests hang, fails the run. What is mutated is the
# cache, and the readers and validators of outside bytes in the crates
# CRATES names below (.cargo/mutants.toml has the files).
#
#   scripts/test-mutants.sh              the mutants of the lines changed
#                                        since this branch left main, in
#                                        every crate below
#   scripts/test-mutants.sh --base REF   ... since it left REF
#   scripts/test-mutants.sh --full       every mutant
#   scripts/test-mutants.sh --list       name every mutant, and run none
#   ... --crate NAME                     only this crate's mutants (given
#                                        again for more than one)
#   ... --jobs N                         build and test N mutants at once,
#                                        each in a copy of the tree (1)
#   ... --shard K/N                      only the K-th of N shares of the
#                                        mutants, for runners side by side
#   ... --most M                         with the changed lines: run none
#                                        if they have more than M mutants,
#                                        and say so (CI's budget; the full
#                                        run that closes a group of tasks
#                                        checks them all)
#   ... -- ARG ...                       the rest to cargo mutants as it
#                                        is: `-- --re src/chunked` for the
#                                        mutants of one file (a `--file`
#                                        adds to the files mutated)
#
#   scripts/test-mutants.sh --full --crate longshore_dns --jobs 4
#
# What is mutated, the time limit and the exclusions are in
# .cargo/mutants.toml. The tool is installed where this runs
# (`cargo install --locked cargo-mutants`), and is no dependency of any
# crate. Its copies of the tree and its results go to target/mutants, a
# directory for each crate.
#
# A surviving mutant is named in target/mutants/<crate>/mutants.out/
# missed.txt, one that hung in timeout.txt. Either write the test that catches it or,
# if no test can tell it from the original, list it in .cargo/mutants.toml
# with the reason.
set -eu
cd "$(dirname "$0")/.."

# The crates whose mutants are run, each against its own tests.
CRATES="longshore_s3_cache longshore_http_client longshore_dns longshore_crc longshore_tls longshore_s3 longshore_statechart longshore_wal"
# The oldest cargo-mutants that reads this script's options.
NEEDS_MAJOR=27

mode=diff
base=main
jobs=1
shard=""
most=""
crates=""
while [ $# -gt 0 ]; do
    case "$1" in
        --full) mode=full ;;
        --list) mode=list ;;
        --crate)
            [ $# -ge 2 ] || { echo "test-mutants: --crate needs a name" >&2; exit 2; }
            case " $CRATES " in
                *" $2 "*) ;;
                *)
                    echo "test-mutants: $2 is not mutation tested; one of: $CRATES" >&2
                    exit 2
                    ;;
            esac
            crates="$crates $2"
            shift
            ;;
        --base)
            [ $# -ge 2 ] || { echo "test-mutants: --base needs a ref" >&2; exit 2; }
            base=$2
            shift
            ;;
        --jobs)
            [ $# -ge 2 ] || { echo "test-mutants: --jobs needs a number" >&2; exit 2; }
            jobs=$2
            shift
            ;;
        --shard)
            [ $# -ge 2 ] || { echo "test-mutants: --shard needs K/N" >&2; exit 2; }
            shard=$2
            shift
            ;;
        --most)
            [ $# -ge 2 ] || { echo "test-mutants: --most needs a number" >&2; exit 2; }
            most=$2
            shift
            ;;
        --)
            shift
            break
            ;;
        *)
            echo "usage: $0 [--full | --list | --base REF] [--crate NAME]... [--jobs N] [--shard K/N] [--most M] [-- ARG...]" >&2
            exit 2
            ;;
    esac
    shift
done
# What is left are cargo mutants' own arguments, passed on as they are.

if ! version=$(cargo mutants --version 2>/dev/null); then
    echo "test-mutants: cargo-mutants is not installed: cargo install --locked cargo-mutants" >&2
    exit 1
fi
major=$(echo "$version" | sed -n 's/^cargo-mutants \([0-9]*\)\..*/\1/p')
if [ -z "$major" ] || [ "$major" -lt "$NEEDS_MAJOR" ]; then
    echo "test-mutants: $version is older than $NEEDS_MAJOR" >&2
    exit 1
fi

sharded=""
if [ -n "$shard" ]; then
    sharded="--shard $shard"
fi

out=target/mutants
mkdir -p "$out"

# The features a crate's tests are run with, beyond its defaults: every
# record provider for TLS, whose code is otherwise not built.
features() {
    case "$1" in
        longshore_tls) echo "--features aws-lc,ring,rustls" ;;
    esac
}

# The test targets a crate's mutants are run against, where not all of
# them: the write-ahead log's fast ones, wal_model in debug (its seeded
# campaigns; the explorations are ignored there), never the explorations
# in release.
tests() {
    case "$1" in
        longshore_wal)
            for t in wal_units wal_props wal_contract wal_alloc wal_model; do
                echo "--cargo-test-arg=--test --cargo-test-arg=$t"
            done
            ;;
    esac
}

# cargo mutants for crate $1, with the arguments after it. Each crate is
# a run of its own, with its own features and tests.
mutants() {
    crate=$1
    shift
    # shellcheck disable=SC2046
    cargo mutants --package "$crate" $(features "$crate") $(tests "$crate") "$@"
}

# The lines this branch changed, uncommitted ones included. A file not
# yet added to git is not in a diff: commit, or run --full.
indiff=""
if [ "$mode" = diff ]; then
    since=$(git merge-base "$base" HEAD)
    diff="$out/changed.diff"
    git diff "$since" -- crates > "$diff"
    if [ ! -s "$diff" ]; then
        echo "test-mutants: nothing under crates/ changed since $base"
        exit 0
    fi
    indiff="--in-diff $diff"
fi

# The crates with mutants to run, and how many they have between them.
run=""
count=0
for c in ${crates:-$CRATES}; do
    # shellcheck disable=SC2086
    listed=$(mutants "$c" --list $indiff "$@")
    [ -n "$listed" ] || continue
    if [ "$mode" = list ]; then
        echo "$listed"
    fi
    run="$run $c"
    count=$((count + $(echo "$listed" | wc -l)))
done
if [ "$mode" = list ]; then
    exit 0
fi
if [ -z "$run" ]; then
    echo "test-mutants: no mutants to run"
    exit 0
fi
if [ "$mode" = diff ] && [ -n "$most" ] && [ "$count" -gt "$most" ]; then
    why="the changed lines have $count mutants, more than the $most this run checks; the full run (--full) that closes a group of tasks checks them"
    echo "test-mutants: $why"
    # Shown on the pull request, so that a skip is never silent.
    if [ -n "${GITHUB_ACTIONS:-}" ]; then
        echo "::warning title=Mutants not run::$why"
    fi
    exit 0
fi
# Every crate is run, whatever the one before found; the run fails if
# any of them did.
failed=""
for c in $run; do
    echo "== $c"
    # shellcheck disable=SC2086
    if ! mutants "$c" $sharded $indiff --jobs "$jobs" --output "$out/$c" "$@"; then
        failed="$failed $c"
    fi
done
if [ -n "$failed" ]; then
    echo "test-mutants: mutants lived or hung in:$failed (target/mutants/<crate>/mutants.out)" >&2
    exit 1
fi
