// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! The answer to a batch erase faces whatever the store sends. Its reader
//! must never panic; every key and code it reports lies inside the input,
//! a key is never empty, and damage ends the report: nothing is read past
//! the first malformed failure. The keys a manifest names, whatever
//! bytes they hold, are reported back as the store would report them,
//! and unescape to themselves.

use libfuzzer_sys::fuzz_target;
use longshore_s3::erase::{write_manifest, Failures};
use longshore_s3::list::unescape;

/// `part` is a slice of `whole`.
fn inside(part: &[u8], whole: &[u8]) -> bool {
    let (a, b) = (whole.as_ptr() as usize, part.as_ptr() as usize);
    part.is_empty() || (b >= a && b + part.len() <= a + whole.len())
}

/// The text between each `<Key>` and the `</Key>` after it.
fn keys_in(doc: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = doc;
    while let Some(at) = rest.windows(5).position(|w| w == b"<Key>") {
        rest = &rest[at + 5..];
        let Some(end) = rest.windows(6).position(|w| w == b"</Key>") else {
            break;
        };
        out.push(&rest[..end]);
        rest = &rest[end + 6..];
    }
    out
}

fuzz_target!(|data: &[u8]| {
    if let Ok(failures) = Failures::parse(data) {
        let all: Vec<_> = failures.collect();
        let errors = all.iter().filter(|f| f.is_err()).count();
        assert!(errors <= 1, "read past damage");
        assert!(
            all.iter().rev().skip(1).all(Result::is_ok),
            "read past damage"
        );
        for f in all.into_iter().flatten() {
            assert!(!f.key_raw().is_empty() && inside(f.key_raw(), data));
            assert!(inside(f.code(), data));
        }
    }

    // Keys made of the input: what a manifest names, a store reports
    // back in its own words, and the reader finds every one of them.
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    let keys: Vec<&str> = text
        .split('\n')
        .filter(|k| !k.is_empty())
        .take(16)
        .collect();
    let mut manifest = vec![0u8; 64 + text.len() * 6 + keys.len() * 32];
    let Some(n) = write_manifest(&mut manifest, &keys) else {
        return;
    };
    let named = keys_in(&manifest[..n]);
    assert_eq!(named.len(), keys.len());
    let mut report = b"<DeleteResult>".to_vec();
    for key in &named {
        report.extend_from_slice(b"<Error><Key>");
        report.extend_from_slice(key);
        report.extend_from_slice(b"</Key><Code>AccessDenied</Code></Error>");
    }
    report.extend_from_slice(b"</DeleteResult>");
    let back: Vec<_> = Failures::parse(&report)
        .expect("a report is read")
        .collect::<Result<_, _>>()
        .expect("a report is whole");
    assert_eq!(back.len(), named.len());
    for ((f, raw), key) in back.iter().zip(&named).zip(&keys) {
        assert_eq!(f.key_raw(), *raw);
        assert_eq!(f.code(), b"AccessDenied");
        let mut out = vec![0u8; raw.len()];
        let n = unescape(raw, &mut out).expect("an escaped key unescapes");
        assert_eq!(
            &out[..n],
            key.as_bytes(),
            "a key named is not the key reported"
        );
    }
});
