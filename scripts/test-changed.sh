#!/bin/sh
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

# Tests what a branch's changes can affect, and nothing else: the
# no-mistakes gate's test command. `scripts/test.sh` stays the whole battery.
#
#   scripts/test-changed.sh [--list] [<base>]
#
# With --list it prints what it would run, and runs nothing.
# The changes are those since the merge base of HEAD and <base>
# (`origin/main` by default, else `main`), committed or not, and new files
# git does not ignore. `scripts/changed.py` says what they affect:
# - each crate with a changed file, every crate that builds on it, and
#   every crate that tests with one of those (its dev-dependencies);
# - the crates that compile in, or name, a changed file of another crate
#   or of the repository;
# - the crates that build a package whose `Cargo.lock` entry changed, and
#   those naming a changed entry of the root manifest's
#   `[workspace.dependencies]`; any other change of the root `Cargo.toml`,
#   or of `.cargo/config.toml`, tests the whole workspace;
# - the loom model checks (`scripts/test-model.sh`) when a crate they check
#   is tested, and the real-kernel checks (`scripts/test-linux.sh`) when
#   the check programs or the facade's e2e tests are, or their scripts
#   changed.
# Nothing affected: it says so and passes.
set -eu
cd "$(dirname "$0")/.."

list=0
if [ "${1:-}" = "--list" ]; then
    list=1
    shift
fi
base=${1:-}
if [ -z "$base" ]; then
    if git rev-parse --verify -q origin/main >/dev/null; then
        base=origin/main
    else
        base=main
    fi
fi
from=$(git merge-base HEAD "$base")
plan=$(python3 scripts/changed.py "$from")

# Run "$@", or with --list only say it.
step() {
    if [ "$list" -eq 1 ]; then
        echo "   would run: $*"
    else
        "$@"
    fi
}
# Each line of the plan is a word, or `test` and a crate: no spaces within.
for line in $(echo "$plan" | tr ' ' ':'); do
    case "$line" in
        test:*)
            crate=${line#test:}
            echo "== cargo test -p $crate"
            step cargo test -p "$crate" --quiet
            ;;
        workspace)
            echo "== cargo test --workspace"
            step cargo test --workspace --quiet
            ;;
        model)
            echo "== the loom model checks"
            step ./scripts/test-model.sh
            ;;
        linux)
            echo "== the real-kernel checks"
            step ./scripts/test-linux.sh
            ;;
        selftest)
            echo "== the tests of scripts/changed.py"
            step python3 scripts/changed_test.py
            ;;
        *)
            echo "test-changed.sh: scripts/changed.py planned '$line'" >&2
            exit 1
            ;;
    esac
done
if [ -z "$plan" ]; then
    echo "== nothing a test checks changed since $base: nothing to test"
fi
