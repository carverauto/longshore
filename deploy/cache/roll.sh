#!/bin/sh
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

# Two rolling updates of the example's cache under load.yaml's readers,
# with store.save on: each pod's log is followed across its restarts, so
# that what each stop saved and how long it took, how long each start took
# to serve, and, at the second update, what each pod served from what it
# had restored and what it fetched again, are all printed, beside the
# readers' counts.
set -eu
out=${1:-/tmp/roll}
mkdir -p "$out"
step() { echo "event $(date +%s) $1"; }
follow() {
    while true; do
        kubectl logs -f "$1" >> "$out/$1.log" 2>/dev/null || true
        sleep 1
    done
}
pids=""
for n in 0 1 2; do
    follow "cache-$n" &
    pids="$pids $!"
done
step "warm under load"
sleep 40
step "first rolling update"
kubectl rollout restart statefulset/cache >/dev/null
kubectl rollout status statefulset/cache --timeout=600s >/dev/null
step "first update done"
sleep 40
step "second rolling update"
kubectl rollout restart statefulset/cache >/dev/null
kubectl rollout status statefulset/cache --timeout=600s >/dev/null
step "second update done"
sleep 5
kill $pids 2>/dev/null || true
for n in 0 1 2; do sed "s|^|cache-$n |" "$out/cache-$n.log"; done
for pod in $(kubectl get pods -l app=load -o name); do
    kubectl logs "$pod" --since=10m | sed "s|^|$pod |"
done
