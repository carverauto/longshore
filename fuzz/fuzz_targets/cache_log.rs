// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

#![no_main]
//! The bytes of the cache's disk tier as a start reads them back, after a
//! kill, a torn write or a drive that lies: a log's header, a cache
//! file's owner page, a log's records and the entries in them. Never a
//! panic, and nothing read that its writer would write otherwise: every
//! header, owner and entry read is written again byte for byte as it was
//! read, in the length it says it takes; a record read holds what its
//! head says, within the most it may; and a verdict on a record from a
//! prefix of the bytes is the verdict on all of them, or that more must
//! be read.
//!
//! The first two bytes are the most a record may hold; the rest is what
//! was read.

use libfuzzer_sys::fuzz_target;

// Compiled straight from their source files; see fuzz/Cargo.toml.
#[allow(dead_code)]
#[path = "../../crates/longshore_s3_cache/src/store/"]
mod store {
    pub mod format;
    pub mod record;
}
use store::format::{record, seal, Entry, Header, Owner, Record, RECORD_HEAD};

fn pages(data: &[u8]) {
    if let Some(h) = Header::get(data) {
        let mut out = [0u8; Header::LEN];
        h.put(&mut out);
        assert_eq!(&out[..], &data[..Header::LEN]);
    }
    if let Some(o) = Owner::get(data) {
        let mut out = [0u8; Owner::LEN];
        o.put(&mut out);
        assert_eq!(&out[..], &data[..Owner::LEN]);
    }
}

/// The entries `bytes` hold, one after the other, each written back.
fn entries(mut bytes: &[u8]) {
    while let Some((e, rest)) = Entry::get(bytes) {
        let took = bytes.len() - rest.len();
        assert_eq!(e.len(), took, "{e:?}");
        let mut out = vec![0u8; took];
        e.put(&mut out);
        assert_eq!(&out[..], &bytes[..took], "{e:?}");
        assert_eq!(Entry::get(&out), Some((e, &[][..])));
        bytes = rest;
    }
}

fn records(data: &[u8], most: usize) {
    let whole = record(data, most);
    match whole {
        Record::Whole { entries: e, len } => {
            assert!(!e.is_empty() && e.len() <= most);
            assert_eq!(len, RECORD_HEAD + e.len());
            let mut again = data[..len].to_vec();
            seal(&mut again);
            assert_eq!(&again[..], &data[..len]);
            entries(e);
        }
        Record::Cut => {
            let said = data
                .get(..4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
            assert!(data.len() < RECORD_HEAD || said.is_some_and(|n| data.len() < RECORD_HEAD + n));
        }
        Record::Bad => {}
    }
    let cut = data.len() / 2;
    match record(&data[..cut], most) {
        Record::Cut => {}
        early => assert_eq!(early, whole),
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((most, rest)) = data.split_first_chunk::<2>() else {
        return;
    };
    let most = usize::from(u16::from_le_bytes(*most));
    pages(rest);
    records(rest, most);
    entries(rest);
});
