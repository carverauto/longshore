#!/bin/sh
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

# Tests what a branch changed, and nothing it did not: the no-mistakes
# gate's test command. `scripts/test.sh` stays the whole battery.
#
#   scripts/test-changed.sh [--list] [<base>]
#
# With --list it prints what it would run, and runs nothing.
# The changes are those since the merge base of HEAD and <base>
# (`origin/main` by default, else `main`), committed or not.
# - Each crate under `crates/` with a changed file: `cargo test -p` it.
# - `Cargo.toml` or `Cargo.lock` at the root: the workspace is built,
#   every target, but not tested.
# - The loom model checks (`scripts/test-model.sh`) when one of the crates
#   they check changed: `longshore_mailbox`, `longshore_s3`,
#   `longshore_s3_cache`.
# - The real-kernel checks (`scripts/test-linux.sh`) when the backends or
#   the check programs changed: `crates/longshore_common/src/io/`,
#   `crates/longshore-bench/src/bin/`, or the scripts that run them.
# Nothing else changed: it says so and passes.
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
changed=$( (git diff --name-only "$from" HEAD; git diff --name-only HEAD) | sort -u)

crates=""
for dir in $(echo "$changed" | sed -n 's#^crates/\([^/]*\)/.*#\1#p' | sort -u); do
    manifest="crates/$dir/Cargo.toml"
    [ -f "$manifest" ] || continue
    name=$(sed -n 's/^name = "\(.*\)"$/\1/p' "$manifest" | head -n 1)
    [ -n "$name" ] && crates="$crates $name"
done

ran=0
# Run "$@", or with --list only say it.
step() {
    if [ "$list" -eq 1 ]; then
        echo "   would run: $*"
    else
        "$@"
    fi
}
if echo "$changed" | grep -qxE 'Cargo\.(toml|lock)'; then
    echo "== the workspace's manifest or lock changed: building every target"
    step cargo build --workspace --all-targets --quiet
    ran=1
fi
for crate in $crates; do
    echo "== cargo test -p $crate"
    step cargo test -p "$crate" --quiet
    ran=1
done
if echo "$crates" | grep -qwE 'longshore_mailbox|longshore_s3|longshore_s3_cache'; then
    echo "== the loom model checks"
    step ./scripts/test-model.sh
    ran=1
fi
if echo "$changed" | grep -qE '^(crates/longshore_common/src/io/|crates/longshore-bench/src/bin/|scripts/(test-linux|linux-checks)\.sh$)'; then
    echo "== the real-kernel checks"
    step ./scripts/test-linux.sh
    ran=1
fi
if [ "$ran" -eq 0 ]; then
    echo "== no crate, manifest or backend changed since $base: nothing to test"
fi
