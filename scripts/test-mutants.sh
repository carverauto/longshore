#!/bin/sh
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

# Mutation testing of the cache with cargo-mutants: each mutant is one
# small change to the code (a comparison turned round, a function's body
# replaced by a constant), built and run against the crate's tests. A
# mutant no test catches, and one whose tests hang, fails the run.
#
#   scripts/test-mutants.sh              the mutants of the lines changed
#                                        since this branch left main
#   scripts/test-mutants.sh --base REF   ... since it left REF
#   scripts/test-mutants.sh --full       every mutant
#   scripts/test-mutants.sh --list       name every mutant, and run none
#   ... --jobs N                         build and test N mutants at once,
#                                        each in a copy of the tree (1)
#   ... --shard K/N                      only the K-th of N shares of the
#                                        mutants, for runners side by side
#   ... --most M                         with the changed lines: run none
#                                        if they have more than M mutants,
#                                        and say so (CI's budget; the full
#                                        run that closes a group of tasks
#                                        checks them all)
#
# What is mutated, the time limit and the exclusions are in
# .cargo/mutants.toml. The tool is installed where this runs
# (`cargo install --locked cargo-mutants`), and is no dependency of any
# crate. Its copy of the tree and its results go to target/mutants.
#
# A surviving mutant is named in target/mutants/mutants.out/missed.txt,
# one that hung in timeout.txt. Either write the test that catches it or,
# if no test can tell it from the original, list it in .cargo/mutants.toml
# with the reason.
set -eu
cd "$(dirname "$0")/.."

# The crates whose tests a mutant is run against.
PACKAGES="longshore_s3_cache"
# The oldest cargo-mutants that reads this script's options.
NEEDS_MAJOR=27

mode=diff
base=main
jobs=1
shard=""
most=""
while [ $# -gt 0 ]; do
    case "$1" in
        --full) mode=full ;;
        --list) mode=list ;;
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
        *)
            echo "usage: $0 [--full | --list | --base REF] [--jobs N] [--shard K/N] [--most M]" >&2
            exit 2
            ;;
    esac
    shift
done

if ! version=$(cargo mutants --version 2>/dev/null); then
    echo "test-mutants: cargo-mutants is not installed: cargo install --locked cargo-mutants" >&2
    exit 1
fi
major=$(echo "$version" | sed -n 's/^cargo-mutants \([0-9]*\)\..*/\1/p')
if [ -z "$major" ] || [ "$major" -lt "$NEEDS_MAJOR" ]; then
    echo "test-mutants: $version is older than $NEEDS_MAJOR" >&2
    exit 1
fi

packages=""
for p in $PACKAGES; do
    packages="$packages --package $p"
done
sharded=""
if [ -n "$shard" ]; then
    sharded="--shard $shard"
fi

out=target/mutants
mkdir -p "$out"

case "$mode" in
    list)
        # shellcheck disable=SC2086
        exec cargo mutants --list $packages
        ;;
    full)
        # shellcheck disable=SC2086
        exec cargo mutants $packages $sharded --jobs "$jobs" --output "$out"
        ;;
esac

# The lines this branch changed, uncommitted ones included. A file not
# yet added to git is not in a diff: commit, or run --full.
since=$(git merge-base "$base" HEAD)
diff="$out/changed.diff"
git diff "$since" -- crates > "$diff"
if [ ! -s "$diff" ]; then
    echo "test-mutants: nothing under crates/ changed since $base"
    exit 0
fi
if [ -n "$most" ]; then
    # shellcheck disable=SC2086
    count=$(cargo mutants --list $packages --in-diff "$diff" | wc -l | tr -d ' ')
    if [ "$count" -gt "$most" ]; then
        why="the changed lines have $count mutants, more than the $most this run checks; the full run (--full) that closes a group of tasks checks them"
        echo "test-mutants: $why"
        # Shown on the pull request, so that a skip is never silent.
        if [ -n "${GITHUB_ACTIONS:-}" ]; then
            echo "::warning title=Mutants not run::$why"
        fi
        exit 0
    fi
fi
# shellcheck disable=SC2086
exec cargo mutants $packages $sharded --jobs "$jobs" --in-diff "$diff" --output "$out"
