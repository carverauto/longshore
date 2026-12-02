// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What an exploration merges states by: each part of a store is in the
//! digest by what can change what the store does next, and by nothing
//! else; and the bytes a store will read again are named exactly.

use crate::store::blocks::{Blocks, Place};
use crate::store::disk::Disk;
use crate::store::fifo::Fifo;
use crate::store::logfile::Step;
use crate::store::{Clock, Placement, Store, StoreConfig, StoreSizes, BLOCK_MIN};
use longshore_common::io::extents::Extents;
use longshore_common::io::{BufId, Limits};
use longshore_common::sim::digest::digest_of;

const BLOCK: u32 = BLOCK_MIN;

/// A store of four chunks in memory with a disk tier of four that keeps
/// a log, its log's chunks taken as an open tier has them.
fn store() -> (Store<Clock>, Extents) {
    let sizes = StoreSizes::new(4, 4)
        .with_block(BLOCK)
        .with_key_max(8)
        .with_disk(4, 2)
        .with_log();
    let before = Limits::BASE.with_small_buffer_size(1024);
    let (limits, config) = StoreConfig::plan(before, sizes).unwrap();
    let (mut s, mut x) = (Store::new(config, &limits), config.extents(&limits));
    let log = s.tier.as_mut().unwrap().log.as_mut().unwrap();
    log.buffers = [x.take(), x.take()];
    log.re.buffer = x.take();
    (s, x)
}

#[test]
fn every_chunk_of_a_store_is_a_dead_buffer_and_each_block_a_live_span() {
    let (mut s, _) = store();
    let first = s.first;
    let dead: Vec<BufId> = s.dead_buffers().collect();
    let all: Vec<BufId> = (0..7).map(|at| BufId::new(first + at)).collect();
    assert_eq!(dead, all, "four of the memory tier and three of the log");
    // A chunk that holds a block is read again, all of it; one that
    // holds none is not.
    (s.owners[1].key, s.owners[3].key) = (5, 6);
    let spans: Vec<(BufId, u32, u32)> = s.live_spans().collect();
    let blocks = [1, 3].map(|at| (BufId::new(first + at), 0, BLOCK));
    assert_eq!(spans[..2], blocks);
}

#[test]
fn the_bytes_a_log_will_read_again_are_its_entries_and_its_records() {
    let (mut s, _) = store();
    let half = BLOCK / 2;
    let log = |of: &mut Store<Clock>, change: &dyn Fn(&mut crate::store::logfile::Log)| {
        change(of.tier.as_mut().unwrap().log.as_mut().unwrap());
    };
    let spans = |of: &Store<Clock>| -> Vec<(BufId, u32, u32)> { of.live_spans().collect() };
    let chunks = s.tier.as_ref().unwrap().log.as_ref().unwrap();
    let [first, second] = chunks.buffers.map(|b| b.unwrap().buf());
    let own = chunks.re.buffer.unwrap().buf();
    // Entries in the second chunk, a record flying from the first; the
    // new log's entries in the second half of its chunk, its record
    // flying from the first half.
    log(&mut s, &|l| {
        (l.step, l.filling, l.fill, l.flying) = (Step::Run, 1, 5, 20);
        (l.re.half, l.re.fill, l.re.flying) = (1, 7, 30);
    });
    assert_eq!(
        spans(&s),
        [
            (second, 8, 13),
            (first, 0, 20),
            (own, half + 8, half + 15),
            (own, 0, 30)
        ]
    );
    // And the other way round.
    log(&mut s, &|l| (l.filling, l.re.half) = (0, 0));
    assert_eq!(
        spans(&s),
        [
            (first, 8, 13),
            (second, 0, 20),
            (own, 8, 15),
            (own, half, half + 30)
        ]
    );
    // While an old log is taken back, what was read of it and is not
    // applied yet.
    log(&mut s, &|l| (l.step, l.at, l.got) = (Step::Replay, 70, 300));
    assert!(spans(&s).contains(&(first, 70, 300)));
    log(&mut s, &|l| l.step = Step::Run);
    assert!(!spans(&s).contains(&(first, 70, 300)));
}

#[test]
fn a_path_is_in_the_digest_by_its_key_and_what_is_known_of_it() {
    let table = |third: &[u8]| {
        let mut paths = crate::store::paths::Paths::new(4, (8, 64), 1);
        assert_eq!(paths.insert(0, b"aa"), Some(0));
        assert_eq!(paths.insert(0, b"ab"), Some(1));
        assert_eq!(paths.insert(0, third), Some(2));
        paths
    };
    let same = digest_of(&table(b"bb"));
    assert_eq!(digest_of(&table(b"bb")), same);
    // A key that differs in its first byte only, in the third slot: the
    // one byte of the table that is at sixteen.
    assert_ne!(digest_of(&table(b"cb")), same);
    let mut sized = table(b"bb");
    sized.get_mut(1).size = 9;
    assert_ne!(digest_of(&sized), same);
    let mut named = table(b"bb");
    named.get_mut(1).named = 2;
    assert_ne!(digest_of(&named), same);
}

#[test]
fn the_block_table_is_in_the_digest_by_what_it_holds_not_by_the_order_it_came() {
    let table = |keys: &[u64]| {
        let mut blocks = Blocks::new(8, 1);
        for key in keys {
            assert!(blocks.insert(*key, Place::Disk(*key as u32)));
        }
        blocks
    };
    let same = digest_of(&table(&[5, 9, 13]));
    assert_eq!(digest_of(&table(&[13, 5, 9])), same);
    assert_ne!(digest_of(&table(&[5, 9])), same);
    assert_ne!(digest_of(&table(&[5, 9, 14])), same);
    let mut moved = table(&[5, 9, 13]);
    assert!(moved.put(9, Place::Disk(1)));
    assert_ne!(digest_of(&moved), same);
}

#[test]
fn a_queue_is_in_the_digest_by_what_waits_in_its_order() {
    let queue = |before: u32, items: &[u64]| {
        let mut fifo = Fifo::new(4, 0u64);
        // Items that came and went: what waits lies further round.
        for gone in 0..before {
            assert!(fifo.push(u64::from(gone) + 100));
            assert_eq!(fifo.pop(), Some(u64::from(gone) + 100));
        }
        for item in items {
            assert!(fifo.push(*item));
        }
        fifo
    };
    let same = digest_of(&queue(0, &[7, 8, 9]));
    for before in 1..6 {
        assert_eq!(digest_of(&queue(before, &[7, 8, 9])), same, "{before} gone");
    }
    assert_ne!(digest_of(&queue(0, &[7, 9, 8])), same);
    assert_ne!(digest_of(&queue(0, &[7, 8])), same);
    assert_ne!(digest_of(&queue(2, &[7, 8, 10])), same);
}

#[test]
fn a_policy_is_in_the_digest_by_each_of_its_hands() {
    let same = digest_of(&Clock::with_disk(4, 4));
    assert_eq!(digest_of(&Clock::with_disk(4, 4)), same);
    let mut memory = Clock::with_disk(4, 4);
    memory.on_memory_admit(2);
    assert_ne!(digest_of(&memory), same);
    let mut disk = Clock::with_disk(4, 4);
    disk.on_disk_admit(2);
    assert_ne!(digest_of(&disk), same);
    assert_ne!(digest_of(&disk), digest_of(&memory));
}

#[test]
fn a_chunk_told_to_a_new_log_counts_only_where_its_cursor_has_passed() {
    let disk = |passed: u32, based: Option<usize>| {
        let mut disk = Disk::new(4, 2, (BLOCK, 4096));
        disk.passed = passed;
        if let Some(at) = based {
            disk.chunks[at].based = true;
        }
        disk
    };
    let same = digest_of(&disk(1, None));
    // Passed: it is what the new log is told next that it changes.
    assert_ne!(digest_of(&disk(1, Some(0))), same);
    // Not passed, the chunk at the cursor among them: left from an
    // earlier rewrite, and read by nothing.
    assert_eq!(digest_of(&disk(1, Some(1))), same);
    assert_eq!(digest_of(&disk(1, Some(3))), same);
    // Where the cursor is, and how many chunks the logs differ on.
    assert_ne!(digest_of(&disk(2, None)), same);
    let mut apart = disk(1, None);
    apart.unbased = 1;
    assert_ne!(digest_of(&apart), same);
    let mut kept = disk(1, None);
    kept.chunks[2].key = 9;
    assert_ne!(digest_of(&kept), same);
}

#[test]
fn a_tier_and_its_log_are_in_the_digest_of_their_store() {
    let same = digest_of(&store().0);
    assert_eq!(digest_of(&store().0), same);
    let changed = |change: &dyn Fn(&mut Store<Clock>)| {
        let (mut s, _) = store();
        change(&mut s);
        digest_of(&s)
    };
    // The store's own, its tier's, and its log's.
    assert_ne!(changed(&|s| s.next_version = 9), same);
    assert_ne!(changed(&|s| s.tier.as_mut().unwrap().writes = 1), same);
    let log = |s: &mut Store<Clock>, change: &dyn Fn(&mut crate::store::logfile::Log)| {
        change(s.tier.as_mut().unwrap().log.as_mut().unwrap());
    };
    assert_ne!(changed(&|s| log(s, &|l| l.fill = 3)), same);
    assert_ne!(changed(&|s| log(s, &|l| l.seq = 4)), same);
    assert_ne!(changed(&|s| log(s, &|l| l.re.attempt = 4)), same);
    // The directory of each file, each in its own room: of the second,
    // one byte.
    let room = store().0.tier.unwrap().log.unwrap().names.len();
    let dir = |first: u8| {
        changed(&|s| {
            log(s, &|l| {
                (l.dirs[room], l.dir_lens[1]) = (first, 1);
            });
        })
    };
    assert_ne!(dir(b'a'), dir(b'b'));
    assert_eq!(dir(b'a'), dir(b'a'));
}
