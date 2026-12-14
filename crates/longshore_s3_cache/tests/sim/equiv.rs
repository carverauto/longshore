// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The equivalence check by seed: the harness the fuzz target
//! `cache_equiv` runs (`tests/common/equiv`), over seeded scripts of each
//! mode alone and of all of them together, without faults (where the
//! cache answers whole unless the object changed) and with the network's
//! faults and the origin's misbehaviour; and a script written out, read
//! as a fuzzer's input is.

use crate::equiv::{keys_of, run, Bytes, Promise, Seeded, Setup, Tally, ALL, FAULTS};
use longshore_common::sim::Faults;

/// Seeds a mix runs.
const SEEDS: u64 = 16;
/// Operations a script makes.
const OPS: u32 = 24;

/// Run every seed of `keys`, with faults or without; the tallies summed.
fn campaign(keys: &[usize], faulty: bool) -> Tally {
    let mut sum = Tally::default();
    for seed in 1..=SEEDS {
        let setup = Setup {
            seed,
            faults: if faulty { FAULTS } else { Faults::NONE },
            misbehave: faulty,
            restarts: true,
            keys,
        };
        let t = run(&setup, &mut Seeded::new(seed, 2 * OPS))
            .unwrap_or_else(|e| panic!("seed {seed}, faults {faulty}: {e}"));
        sum.reads += t.reads;
        sum.served += t.served;
        sum.absent += t.absent;
        sum.stale += t.stale;
        sum.cut += t.cut;
        sum.errors += t.errors + t.lost;
        sum.excused += t.excused;
        sum.writes += t.writes;
        sum.restarts += t.restarts;
    }
    sum
}

/// Each mode alone, and all together; and that the runs did what they
/// are for: reads served, writes made, restarts, and with faults, errors.
fn each(faulty: bool) {
    let mixes = [
        keys_of(Promise::Immutable),
        keys_of(Promise::Through),
        keys_of(Promise::Ttl),
        keys_of(Promise::Validate),
        keys_of(Promise::Relayed),
        ALL.to_vec(),
    ];
    for keys in mixes {
        let t = campaign(&keys, faulty);
        assert!(t.served > t.reads / 3, "{keys:?}: {t:?}");
        assert!(t.restarts > 0 && t.writes > 0, "{keys:?}: {t:?}");
        if faulty {
            assert!(t.errors > 0, "{keys:?}: faults that failed nothing: {t:?}");
        }
    }
}

#[test]
fn every_read_without_faults_is_one_the_history_and_the_mode_allow() {
    each(false);
}

#[test]
fn every_read_with_faults_is_one_the_history_and_the_mode_allow() {
    each(true);
}

#[test]
fn a_script_of_bytes_reads_each_mode_written_around_and_through_it() {
    // For each key: a whole read, a write around the cache of two blocks
    // and more, a range read, a PUT through it of a block, a HEAD, time
    // past the period, a notice, a whole read, every answer awaited, a
    // restart, and a whole read again. An operation is two bytes: its kind and key, then its
    // client and argument (`script::next`).
    let mut script = Vec::new();
    for k in 0u8..6 {
        let key = k << 4;
        script.extend_from_slice(&[
            key,
            0,
            key | 10,
            4 << 1,
            key,
            2 << 1,
            key | 6,
            2 << 1 | 1,
            key,
            1 << 1,
            key | 13,
            3 << 1,
            key | 9,
            0,
            key,
            1,
            key | 14,
            0,
            key | 15,
            0,
            key,
            0,
        ]);
    }
    let setup = Setup {
        seed: 7,
        faults: Faults::NONE,
        misbehave: false,
        restarts: true,
        keys: &ALL,
    };
    let t = run(&setup, &mut Bytes(&script)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((t.reads, t.writes, t.restarts), (30, 12, 6), "{t:?}");
    assert_eq!((t.errors, t.lost, t.absent), (0, 0, 0), "{t:?}");
}

#[test]
fn a_notice_during_a_response_ends_it_failed_and_it_is_excused() {
    // `fuzz/artifacts/cache_equiv/crash-fa12790f…`, which found the
    // check too strict: client 1 reads `imm/a`, two blocks and more and
    // never changed, while client 0 reads a byte of it and then sends a
    // notice of it. The notice forgets the path, and the response in
    // flight ends as failed: a change, as far as the cache can tell. The
    // first byte sets the run up (no faults, no misbehaviour, no
    // restarts, seed 4, which meets the notice with the response since a
    // start syncs its log's directory); the rest is the script.
    let input = [
        0x20u8, 0x41, 0x01, 0x01, 0xde, 0x00, 0x01, 0x09, 0x00, 0x44, 0x2e, 0x36, 0x31, 0x22, 0x1d,
    ];
    let setup = Setup {
        seed: u64::from(input[0] >> 3),
        faults: Faults::NONE,
        misbehave: false,
        restarts: false,
        keys: &ALL,
    };
    let t = run(&setup, &mut Bytes(&input[1..])).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((t.cut, t.excused, t.errors), (1, 1, 0), "{t:?}");
}

#[test]
fn restarts_in_a_row_leave_no_old_log_behind() {
    // `cache_equiv`'s scheduled runs from 2026-12-08: a start renamed its
    // new log over the old one and synced no directory, so each log it
    // replaced stayed on the disk, which has room for sixteen files; the
    // fifteenth restart in a row found none for its new log, and its tier
    // went off with `NoSpace`. Each start syncs the directory now.
    let script = [0xffu8; 2 * 40];
    let setup = Setup {
        seed: 31,
        faults: Faults::NONE,
        misbehave: false,
        restarts: true,
        keys: &ALL,
    };
    let t = run(&setup, &mut Bytes(&script)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(t.restarts, 40, "{t:?}");
}

#[test]
fn a_client_gone_while_its_read_is_relayed_leaves_the_books_agreeing() {
    // `fuzz/artifacts/cache_equiv/crash-f473dd20…`, cut short. With the
    // network's faults and seed 13: client 1 reads a byte of `imm/a`;
    // every answer is awaited; client 0 reads bytes 0-99 of `raw/a`,
    // under no mode, and client 1 reads it whole. Client 1's connection
    // is reset while its read is relayed: the cache closes the slot, the
    // close completes, and the slot waits for its call at the origin to
    // end (`serve.rs`, `free_if_closed`), which it then does. For those
    // two steps `Cache::audit` says "a closing slot waits for nothing".
    let t = replay("6d00afaeb451b45151").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(t.reads, 3, "{t:?}");
}

/// The script in `hex`, its first byte the run's setup, as the fuzz
/// target reads it: the network's faults (bit 0), the origin's
/// misbehaviour (bit 1), restarts (bit 2), the seed (the rest).
fn replay(hex: &str) -> Result<Tally, String> {
    let input: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let setup = Setup {
        seed: u64::from(input[0] >> 3),
        faults: if input[0] & 1 == 0 {
            Faults::NONE
        } else {
            FAULTS
        },
        misbehave: input[0] & 2 != 0,
        restarts: input[0] & 4 != 0,
        keys: &ALL,
    };
    run(&setup, &mut Bytes(&input[1..]))
}

#[test]
fn a_tier_short_of_chunks_for_a_moment_answers_whole_without_a_fault() {
    // From `fuzz/artifacts/cache_equiv/`, without faults, the memory tier
    // six chunks with a disk tier behind it. `crash-5d945983…`: client 0
    // reads `imm/a` (two blocks and more) whole four times; client 1
    // reads `val/a` from byte 300; client 0 reads 20 bytes across the
    // first boundary of `raw/a`, relayed; client 1 reads `thr/a`, a byte,
    // whole: 503 SlowDown. `crash-35f2ef46…`: client 0 reads `imm/a`
    // whole four times; `thr/b` is written around the cache; client 0
    // reads `val/a` whole and two ranges of `thr/a`; client 1 PUTs 700
    // bytes at `thr/b`: 503 SlowDown. In each, `Store::take` found no
    // chunk once (the store's `uncached` count is 1), every victim being
    // written to disk.
    for hex in [
        "240000000000000000412bb196d1d1",
        "bc02000000000000702b034440701c13448609",
    ] {
        let t = replay(hex).unwrap_or_else(|e| panic!("{hex}: {e}"));
        assert_eq!((t.errors, t.lost), (0, 0), "{hex}: {t:?}");
    }
}
