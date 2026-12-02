#!/bin/sh
# Copyright 2026 Carver Automation Corporation.
#
# Licensed under the Apache License, Version 2.0 (the "License").
# SPDX-License-Identifier: Apache-2.0

# Scale the example's cache up and down under load.yaml's readers, and
# print every second of their counts beside the moments the cache was
# scaled: what a reader saw while the cluster changed under it.
set -eu
step() { echo "event $(date +%s) $1"; }
step "replicas=3 under load"
sleep 30
step "scale to 5"; kubectl scale statefulset cache --replicas=5 >/dev/null
sleep 45
step "scale to 2"; kubectl scale statefulset cache --replicas=2 >/dev/null
sleep 60
step "scale to 3"; kubectl scale statefulset cache --replicas=3 >/dev/null
sleep 45
step "end"
for pod in $(kubectl get pods -l app=load -o name); do
    kubectl logs "$pod" --since=6m | sed "s|^|$pod |"
done
