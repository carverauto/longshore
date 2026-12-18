#!/bin/sh
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

# The explorations' model checker, stateright, comes from a git fork; the
# explorer built on it, longshore_explore, and the simulator,
# longshore_sim, are never published, and ultrastate_sim is not published
# yet. All four are named only under [dev-dependencies], by path or git.
# cargo leaves such a dependency out of a published manifest; this
# packages every crate that names one and fails if a packaged manifest
# still does.
set -eu
cd "$(dirname "$0")/.."

out=target/package-check
# Packaged together, as they are released together: each crate resolves the
# others' new versions, features included, from this workspace.
rm -f "$out"/package/*.crate
# A crate marked `publish = false` is never released, so neither packaged
# nor checked: longshore-bench, and longshore_s3_cache until it is done.
excluded=""
for manifest in crates/*/Cargo.toml; do
    grep -q '^publish = false' "$manifest" || continue
    excluded="$excluded --exclude $(sed -n 's/^name = "\(.*\)"/\1/p' "$manifest" | head -n 1)"
done
# $excluded is a list of words.
# shellcheck disable=SC2086
cargo package --workspace $excluded --no-verify --allow-dirty \
    --target-dir "$out" >/dev/null
found=0
for manifest in crates/*/Cargo.toml; do
    grep -q '^stateright\|^longshore_explore\|^longshore_sim\|^ultrastate_sim' "$manifest" || continue
    grep -q '^publish = false' "$manifest" && continue
    crate=$(sed -n 's/^name = "\(.*\)"/\1/p' "$manifest" | head -n 1)
    found=$((found + 1))
    archive=$(find "$out/package" -maxdepth 1 -name "$crate-[0-9]*.crate" | head -n 1)
    if [ -z "$archive" ]; then
        echo "ERROR: cargo package left no archive for $crate in $out/package" >&2
        exit 1
    fi
    root=$(basename "$archive" .crate)
    if ! packaged=$(tar -xzf "$archive" -O "$root/Cargo.toml"); then
        echo "ERROR: $archive holds no $root/Cargo.toml" >&2
        exit 1
    fi
    if ! echo "$packaged" | grep -q "^name = \"$crate\""; then
        echo "ERROR: the packaged manifest of $crate does not name it" >&2
        exit 1
    fi
    # As a dependency only: the lint table names the cfg longshore_explore.
    named='stateright\|longshore_explore\]\|^longshore_explore *=\|longshore_sim\|ultrastate_sim'
    if echo "$packaged" | grep -q "$named"; then
        echo "ERROR: the packaged manifest of $crate names stateright, longshore_explore, longshore_sim or ultrastate_sim" >&2
        echo "$packaged" | grep -n "$named" >&2
        exit 1
    fi
    echo "$crate: stateright, longshore_explore, longshore_sim and ultrastate_sim left out of the packaged manifest"
done
if [ "$found" -eq 0 ]; then
    echo "ERROR: no crate names stateright, longshore_explore or longshore_sim; the check checked nothing" >&2
    exit 1
fi
