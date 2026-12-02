// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The keys of a DeleteObjects, read from its body.

use super::{next_key, unescape};

fn keys(body: &str) -> Vec<String> {
    let (mut at, mut out) = (0, Vec::new());
    while let Some((raw, next)) = next_key(body.as_bytes(), at) {
        let mut room = [0u8; 64];
        let len = unescape(raw, &mut room).expect("decodes");
        out.push(String::from_utf8(room[..len].to_vec()).expect("text"));
        at = next;
    }
    out
}

#[test]
fn every_key_is_read_its_escapes_undone() {
    let body = "<Delete><Object><Key>a/b</Key></Object><Object><Key>d&amp;e&lt;&#233;&#x41;</Key>\
<VersionId>v</VersionId></Object><Quiet>true</Quiet></Delete>";
    assert_eq!(keys(body), ["a/b", "d&e<éA"]);
}

#[test]
fn a_key_that_does_not_fit_or_decode_is_none() {
    assert_eq!(unescape(b"abc", &mut [0u8; 2]), None);
    assert_eq!(unescape(b"a&bogus;", &mut [0u8; 8]), None);
    assert_eq!(unescape(b"a&amp", &mut [0u8; 8]), None);
    assert_eq!(keys("<Key>unclosed"), Vec::<String>::new());
}
