// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

use super::{peer_kind, shard_socket_name, K_HOP_OPEN, K_HOP_RECV, K_HOP_SEND, MARK, PATH_MOST};
use crate::conn::{K_CLOSE, K_RECV, K_SEND};

#[test]
fn a_cores_socket_is_named_by_its_number() {
    let mut out = [0u8; 32];
    assert_eq!(shard_socket_name(0, &mut out), b"longshore-0.sock");
    assert_eq!(shard_socket_name(7, &mut out), b"longshore-7.sock");
    assert_eq!(shard_socket_name(63, &mut out), b"longshore-63.sock");
    assert_eq!(
        shard_socket_name(u16::MAX, &mut out),
        b"longshore-65535.sock"
    );
}

#[test]
fn only_the_relays_operations_are_on_the_owners_socket() {
    for kind in [K_HOP_OPEN, K_HOP_SEND, K_HOP_RECV] {
        assert!(peer_kind(kind));
    }
    for kind in [K_RECV, K_SEND, K_CLOSE] {
        assert!(!peer_kind(kind));
    }
}

#[test]
fn the_mark_is_one_header_line() {
    assert!(MARK.ends_with(b"\r\n"));
    assert_eq!(MARK.iter().filter(|b| **b == b'\n').count(), 1);
    assert!(MARK.starts_with(b"x-longshore-hop:"));
    // A socket's path fits a `sockaddr_un`.
    assert_eq!(PATH_MOST, 107);
}
