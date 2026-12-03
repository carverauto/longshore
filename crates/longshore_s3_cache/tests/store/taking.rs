// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A log taken back, at its edges: each cache file is asked whose it
//! is, a record is as long as its chunk lets it be and no longer, and a
//! mark ends a log only if nothing lies behind it.

use crate::deck::{self, Deck};
use crate::logging::{holds, kept, sizes};
use crate::restoring::stopped;
use crate::saving::{self, cached};
use crate::scripted::Scripted;
use crate::shelf::BLOCK;
use longshore_s3_cache::store::Version;

/// A record of `entries`: their length, their CRC-32C, and they.
fn record(entries: &[u8]) -> Vec<u8> {
    let mut out = (entries.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(&longshore_crc::crc32c(entries).to_le_bytes());
    out.extend_from_slice(entries);
    out
}

/// Write `bytes` into the log of a deck whose process is gone, at `at`.
fn append(d: &mut Deck<Scripted>, at: u64, bytes: &[u8]) {
    // As much at a time as a buffer of the test's takes.
    for (k, part) in bytes.chunks(512).enumerate() {
        d.scribble(deck::LOG, at + 512 * k as u64, part);
    }
}

/// An entry that names path slot 7 for an object of no bytes: a slot
/// that holds no block may be named again and again.
fn named(key: [u8; 4]) -> Vec<u8> {
    let mut entry = vec![1];
    entry.extend_from_slice(&7u32.to_le_bytes());
    entry.extend_from_slice(&0u64.to_le_bytes());
    entry.extend_from_slice(&0u16.to_le_bytes());
    entry.extend_from_slice(&[1]);
    entry.extend_from_slice(&4u16.to_le_bytes());
    // No lines known that describe it.
    entry.extend_from_slice(&u16::MAX.to_le_bytes());
    entry.extend_from_slice(b"e");
    entry.extend_from_slice(&key);
    entry
}

#[test]
fn every_cache_file_is_asked_whose_it_is() {
    for drive in 0..2 {
        let (mut d, _) = kept();
        d.io.process_exit();
        // The page that starts the file, with another start's name in it.
        d.scribble(&deck::path(drive), 20, &[0x5a; 16]);
        let mut next = d.killed(sizes(), Scripted::default());
        next.open();
        assert_eq!(holds(&next), (0, 0), "drive {drive}");
    }
    let (d, _) = kept();
    let mut whole = d.killed(sizes(), Scripted::default());
    whole.open();
    assert_eq!(holds(&whole), (1, 3));
}

#[test]
fn a_record_is_as_long_as_its_chunk_lets_it_be_and_no_longer() {
    let most = BLOCK as usize - 8;
    // Six hundred entries in one record: more than an eighth of what a
    // record takes, and less than all of it.
    let many: Vec<u8> = (0..600u32).flat_map(|k| named(k.to_le_bytes())).collect();
    assert!(
        many.len() > most / 8 && many.len() < most,
        "{} bytes",
        many.len()
    );
    let (mut d, _) = kept();
    let end = d.s.store.log_bytes();
    d.io.process_exit();
    append(&mut d, end, &record(&many));
    let mut next = d.killed(sizes(), Scripted::default());
    next.open();
    assert_eq!(holds(&next), (1, 3), "a long record is a record");

    // A length no record has: the log does not check, whatever follows.
    let (mut over, _) = kept();
    over.io.process_exit();
    let mut head = (most as u32 + 1).to_le_bytes().to_vec();
    head.extend_from_slice(&[0; 4]);
    append(&mut over, end, &head);
    let mut cold = over.killed(sizes(), Scripted::default());
    cold.open();
    assert_eq!(holds(&cold), (0, 0), "longer than a chunk takes");

    // The longest there is, cut by the end of the file: the last append
    // of a process that was killed, and the log up to it is true.
    let (mut cut, _) = kept();
    cut.io.process_exit();
    let mut longest = (most as u32).to_le_bytes().to_vec();
    longest.extend_from_slice(&[0; 4]);
    append(&mut cut, end, &longest);
    let mut warm = cut.killed(sizes(), Scripted::default());
    warm.open();
    assert_eq!(holds(&warm), (1, 3));
}

#[test]
fn a_mark_ends_a_log_of_another_boot_only_with_nothing_behind_it() {
    let found = |behind: &[u8]| -> (Vec<u32>, Version) {
        let (mut d, v) = stopped();
        let end = d.s.store.log_bytes();
        d.io.process_exit();
        if !behind.is_empty() {
            append(&mut d, end, behind);
        }
        let mut next = d.rebooted(saving::sizes(), Scripted::default());
        next.open();
        (cached(&mut next, v), v)
    };
    assert_eq!(found(&[]).0, [0, 1, 2, 3]);
    // The start of a record that was never whole.
    assert_eq!(found(&[9, 0, 0]).0, []);
    assert_eq!(found(&[9, 0, 0, 0, 1, 2, 3, 4, 5]).0, []);
}
