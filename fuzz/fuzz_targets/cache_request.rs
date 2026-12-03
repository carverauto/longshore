// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! A request head from any client, read as the cache reads it: what it
//! names, the range it asks for and its conditions. Never a panic; a key
//! decoded fits the room it was given and is UTF-8; an upload named lies
//! in the target; and a range resolved lies within the object.
//!
//! The first byte is the room for the key; the rest is the head.

use libfuzzer_sys::fuzz_target;
use longshore_http_client::head::parse_request;

// Compiled straight from their source files; see fuzz/Cargo.toml. The
// inline module sets the directory, so `request.rs` finds its own
// submodules under `src/request/` as it does in the crate.
#[allow(dead_code)]
#[path = "../../crates/longshore_s3_cache/src/"]
mod cache {
    pub mod conditions;
    pub mod heads;
    pub mod range;
    pub mod request;
}
// What the included files name at their crate's root.
use cache::conditions::{check, Verdict};
use cache::heads;
use cache::range::{Range, Resolved};
use cache::request::Request;

/// The buckets this target knows.
fn origins(bucket: &[u8]) -> Option<u16> {
    match bucket {
        b"b" => Some(0),
        b"my.bucket" => Some(1),
        _ => None,
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&room, buf)) = data.split_first() else {
        return;
    };
    let Ok(Some(head)) = parse_request(buf, 4096) else {
        return;
    };
    let mut key = [0u8; 256];
    let key = &mut key[..usize::from(room)];
    if let Ok(r) = Request::read(&head, buf, origins, key) {
        assert!(r.target.key_len <= key.len());
        assert!(core::str::from_utf8(&key[..r.target.key_len]).is_ok());
        if let Some(upload) = r.upload {
            assert!(!upload.get(head.target(buf)).is_empty());
        }
    }
    let fields = head.fields();
    let range = Range::of(fields, buf);
    let said = fields.content_length().unwrap_or(u64::from(room));
    for size in [0, 1, u64::from(room), said, u64::MAX] {
        match range.resolve(size) {
            Resolved::Whole => assert_eq!(range, Range::Whole),
            Resolved::Part { first, last } => assert!(first <= last && last < size),
            Resolved::Unsatisfiable => assert!(range != Range::Whole),
        }
    }
    let etag = fields.header(buf, "x-etag").unwrap_or(b"\"e\"");
    // With no condition, the object is served, whatever its date.
    let conditioned = [
        "if-match",
        "if-none-match",
        "if-modified-since",
        "if-unmodified-since",
    ]
    .iter()
    .any(|name| fields.header(buf, name).is_some());
    for modified in [None, Some(0), Some(u64::from(room) << 24), Some(u64::MAX)] {
        let verdict = check(fields, buf, etag, modified);
        assert!(conditioned || verdict == Verdict::Serve);
    }
});
