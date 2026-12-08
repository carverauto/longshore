// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! resolv.conf, any text: never a panic; each address read is named by a
//! `nameserver` line of the file, in the file's order, and none is an
//! IPv6 link-local address; and the addresses read, written again one
//! `nameserver` line each, are read back the same.

use libfuzzer_sys::fuzz_target;
use std::net::IpAddr;

// Compiled straight from its source file; see fuzz/Cargo.toml.
#[allow(dead_code)]
#[path = "../../crates/longshore_dns/src/codec.rs"]
mod codec;
use codec::parse_resolv_conf;

/// The addresses of the file's `nameserver` lines, in order, as a plain
/// reading of it gives them, link-local ones too.
fn named(text: &str) -> Vec<IpAddr> {
    text.lines()
        .filter_map(|l| match l.split_whitespace().collect::<Vec<_>>()[..] {
            ["nameserver", addr, ..] => addr.parse().ok(),
            _ => None,
        })
        .collect()
}

fn link_local(ip: &IpAddr) -> bool {
    matches!(ip, IpAddr::V6(a) if a.segments()[0] & 0xffc0 == 0xfe80)
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    let read = parse_resolv_conf(text);
    let plain: Vec<IpAddr> = named(text).into_iter().filter(|ip| !link_local(ip)).collect();
    assert_eq!(read, plain);
    let written: String = read.iter().map(|ip| format!("nameserver {ip}\n")).collect();
    assert_eq!(parse_resolv_conf(&written), read);
});
