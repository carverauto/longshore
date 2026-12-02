// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Which requests are the cluster's calls.

use super::ClusterCall;

#[test]
fn only_a_get_of_exactly_the_call_is_one() {
    assert_eq!(
        ClusterCall::of(b"GET", b"/?x-longshore-shards"),
        Some(ClusterCall::Shards)
    );
    assert_eq!(
        ClusterCall::of(b"GET", b"/?x-longshore-membership"),
        Some(ClusterCall::Membership)
    );
    // As a signed request writes it: the name, and an empty value.
    assert_eq!(
        ClusterCall::of(b"GET", b"/?x-longshore-membership="),
        Some(ClusterCall::Membership)
    );
    for (method, target) in [
        (&b"POST"[..], &b"/?x-longshore-shards"[..]),
        (b"GET", b"/bucket/?x-longshore-shards"),
        (b"GET", b"/?x-longshore-shards&x=1"),
        (b"GET", b"/?x-longshore-notice"),
        (b"HEAD", b"/?x-longshore-membership"),
        (b"GET", b"/?x-longshore-membership=1"),
    ] {
        assert_eq!(ClusterCall::of(method, target), None);
    }
}
