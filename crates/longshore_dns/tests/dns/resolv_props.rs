// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Property tests (Hegel) for reading resolv.conf.

use hegel::generators as gs;
use hegel::TestCase;
use longshore_dns::codec::parse_resolv_conf;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

fn addr(tc: &TestCase) -> IpAddr {
    match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => IpAddr::V4(Ipv4Addr::from(tc.draw(gs::integers::<u32>()))),
        // Link-local now and then, which is left out: anywhere in
        // fe80::/10 (RFC 4291), not only under fe80::/16.
        1 => {
            let first = 0xfe80_u16 | tc.draw(gs::integers::<u16>().max_value(0x3f));
            let low = tc.draw(gs::integers::<u128>()) >> 16;
            IpAddr::V6(Ipv6Addr::from(u128::from(first) << 112 | low))
        }
        _ => IpAddr::V6(Ipv6Addr::from(tc.draw(gs::integers::<u128>()))),
    }
}

fn blanks(tc: &TestCase, least: usize) -> String {
    (0..tc.draw(gs::integers::<usize>().min_value(least).max_value(3)))
        .map(|_| if tc.draw(gs::booleans()) { ' ' } else { '\t' })
        .collect()
}

/// A file of `nameserver` lines among the other lines a resolv.conf
/// holds, written with any spacing and line ends, gives back the
/// addresses of its `nameserver` lines in order, those that name an
/// interface (IPv6 link-local) left out.
#[hegel::test]
fn the_nameservers_of_a_file_are_read_in_order(tc: TestCase) {
    let mut text = String::new();
    let mut want = Vec::new();
    for _ in 0..tc.draw(gs::integers::<usize>().max_value(8)) {
        let end = if tc.draw(gs::booleans()) {
            "\r\n"
        } else {
            "\n"
        };
        let line = match tc.draw(gs::integers::<u8>().max_value(4)) {
            0 => "# nameserver 192.0.2.1".to_string(),
            1 => format!("search{}example.com", blanks(&tc, 1)),
            2 => "options ndots:2 timeout:1".to_string(),
            3 => format!("nameserver{}not-an-address", blanks(&tc, 1)),
            _ => {
                let ip = addr(&tc);
                // Link-local is fe80::/10 (RFC 4291 section 2.5.6).
                if !matches!(ip, IpAddr::V6(a) if a.segments()[0] & 0xffc0 == 0xfe80) {
                    want.push(ip);
                }
                let after = if tc.draw(gs::booleans()) {
                    " # primary"
                } else {
                    ""
                };
                format!(
                    "{}nameserver{}{ip}{}{after}",
                    blanks(&tc, 0),
                    blanks(&tc, 1),
                    blanks(&tc, 0)
                )
            }
        };
        text += &line;
        text += end;
    }
    assert_eq!(parse_resolv_conf(&text), want, "{text:?}");
}

/// Any text never panics, and every address read is named on a line of
/// it, so no more addresses come back than the text has lines.
#[hegel::test]
fn any_text_reads_no_more_addresses_than_lines(tc: TestCase) {
    let text = tc.draw(gs::text().max_size(400));
    let read = parse_resolv_conf(&text);
    assert!(read.len() <= text.lines().count());
    for ip in read {
        assert!(
            text.contains(&ip.to_string()) || ip.is_ipv6(),
            "{ip} in {text:?}"
        );
    }
}
