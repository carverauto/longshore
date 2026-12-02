// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The check at rest of a store with a disk tier, shown each kind of
//! disagreement: books no call of the store leaves behind, so they are
//! written here by hand.

use super::{COUNTS, DISK, DISK_FREE, ENTRY, FREE, PATH, RESERVE};
use crate::store::blocks::Place;
use crate::store::disk::Use;
use crate::store::key::block_key;
use crate::store::{Clock, DiskFiles, Path, Store, StoreConfig, StoreSizes, Version, BLOCK_MIN};
use longshore_common::io::extents::Extents;
use longshore_common::io::{Completions, Io, Limits};
use longshore_common::sim::{DiskConfig, Faults, SimIo};

const A: Path<'static> = Path::new(0, b"a");
const B: Path<'static> = Path::new(0, b"b");

/// A store of four chunks in memory and four on one drive: object `a`,
/// version 1, has its one block in disk chunk 0, and `b`, version 2, its
/// one block in memory.
fn store() -> (Store<Clock>, Extents, SimIo) {
    let sizes = StoreSizes::new(4, 4)
        .with_block(BLOCK_MIN)
        .with_key_max(8)
        .with_disk(4, 1)
        .with_disk_ops(2, 2);
    let before = Limits::BASE.with_small_buffer_size(1024);
    let (limits, config) = StoreConfig::plan(before, sizes).unwrap();
    let (mut s, mut x) = (Store::new(config, &limits), config.extents(&limits));
    let mut io = SimIo::new(limits, 1, Faults::NONE);
    io.setup_disk(
        DiskConfig::BASE
            .with_max_files(2)
            .with_max_dirs(1)
            .with_max_bytes_per_file(1 << 20)
            .with_max_name_len(32)
            .with_sector_size(4096),
    );
    let files = DiskFiles::new(&["tier.cache"]);
    s.open_disk(&mut io, &mut x, &files).unwrap();
    rest(&mut s, &mut x, &mut io);
    for path in [A, B] {
        let version = s.learn(&mut x, path, (b"e", 1), 0).unwrap();
        let chunk = s.take(&mut x).unwrap();
        s.insert(&mut x, path, (version, 0), chunk).unwrap();
        assert!(!s.release(&mut x, chunk));
    }
    // The block of `a`, in chunk 0, goes to disk.
    assert!(s.queue(0, block_key(Version(1), 0)));
    rest(&mut s, &mut x, &mut io);
    assert_eq!((s.memory_blocks(), s.disk_blocks()), (1, 1));
    (s, x, io)
}

/// Run until the tier has nothing in flight.
fn rest(s: &mut Store<Clock>, x: &mut Extents, io: &mut SimIo) {
    let mut out = Completions::new(16);
    s.poll(io, x);
    while !s.at_rest() {
        io.tick(true, &mut out).unwrap();
        while let Some(c) = out.pop() {
            assert!(s.on_completion(io, x, c));
        }
        s.poll(io, x);
    }
    while s.next_event().is_some() {}
}

/// What the check says of the store after `change`.
fn after(change: impl FnOnce(&mut Store<Clock>, &mut Extents)) -> Option<&'static str> {
    let (mut s, mut x, _io) = store();
    change(&mut s, &mut x);
    s.audit(&x, &[]).err().map(|b| b.what())
}

#[test]
fn a_store_with_a_block_in_each_tier_agrees() {
    assert_eq!(after(|_, _| {}), None);
}

#[test]
fn a_disk_chunk_that_keeps_a_block_is_named_by_the_blocks_entry() {
    let key = block_key(Version(1), 0);
    // Its entry names another chunk.
    let elsewhere = after(|s, _| assert!(s.blocks.put(key, Place::Disk(1))));
    assert_eq!(elsewhere, Some(DISK));
    // Its entry is gone: the index has a block fewer than the tiers.
    let gone = after(|s, _| assert!(s.blocks.remove(key).is_some()));
    assert_eq!(gone, Some(ENTRY));
}

#[test]
fn a_block_on_disk_is_of_a_path_at_its_current_version() {
    assert_eq!(after(|s, _| s.paths.get_mut(0).version = 9), Some(PATH));
    assert_eq!(after(|s, _| s.paths.get_mut(0).used = false), Some(PATH));
    assert_eq!(after(|s, _| s.paths.get_mut(0).size = 0), Some(PATH));
}

#[test]
fn a_path_counts_its_blocks_in_both_tiers_and_the_store_those_in_memory() {
    // `a` has one block, on disk, and none in memory.
    for (blocks, in_memory) in [(0, 0), (2, 0), (1, 1)] {
        let miscounted = after(|s, _| {
            (s.paths.get_mut(0).blocks, s.paths.get_mut(0).in_memory) = (blocks, in_memory);
        });
        assert_eq!(miscounted, Some(COUNTS), "{blocks} {in_memory}");
    }
    for blocks in [0, 2] {
        assert_eq!(after(|s, _| s.in_memory = blocks), Some(COUNTS));
    }
}

#[test]
fn every_disk_chunk_is_free_kept_being_written_or_waiting_for_a_read() {
    // A chunk that is being written, with no write in flight.
    let lost = after(|s, _| {
        s.tier.as_mut().unwrap().disk.get_mut(1).state = Use::Writing;
    });
    assert_eq!(lost, Some(DISK_FREE), "one of the free is not free");
    let unwritten = after(|s, _| {
        let tier = s.tier.as_mut().unwrap();
        assert_eq!(tier.disk.take(*tier.disk.get(0).unwrap()), Some(1));
    });
    assert_eq!(unwritten, Some(DISK), "taken for a write that is not there");
    let counted = after(|s, _| s.tier.as_mut().unwrap().writes = 1);
    assert_eq!(counted, Some(DISK), "a write counted that is not there");
}

#[test]
fn a_disk_chunk_that_lost_its_block_waits_only_for_a_read() {
    let (mut s, mut x, mut io) = store();
    let chunk = s.read(&mut io, &mut x, Version(1), 0).unwrap();
    assert!(s.forget(&mut x, A));
    assert_eq!(
        s.tier.as_ref().unwrap().disk.get(0).unwrap().state,
        Use::Doomed
    );
    assert_eq!(s.audit(&x, &[chunk]), Ok(()), "its read is in flight");
    s.tier.as_mut().unwrap().disk.get_mut(0).reading = None;
    assert_eq!(s.audit(&x, &[chunk]).err().map(|b| b.what()), Some(DISK));
}

#[test]
fn a_chunk_the_files_read_into_is_answered_for_once() {
    let (mut s, mut x, mut io) = store();
    let chunk = s.read(&mut io, &mut x, Version(1), 0).unwrap();
    assert_eq!(s.audit(&x, &[chunk]), Ok(()), "held by its reader");
    assert_eq!(s.audit(&x, &[chunk, chunk]), Ok(()));
    // The reader lets go: the files hold it until the read has ended.
    assert!(!s.release(&mut x, chunk));
    assert_eq!(s.audit(&x, &[]), Ok(()), "held by the files");
    rest(&mut s, &mut x, &mut io);
    assert_eq!(s.audit(&x, &[]), Ok(()), "and free when they are done");
    assert_eq!(x.free_count(), 3);
    // A chunk taken that nobody answers for is still found.
    let taken = s.take(&mut x).unwrap();
    assert_eq!(s.audit(&x, &[]).err().map(|b| b.what()), Some(FREE));
    assert_eq!(s.audit(&x, &[taken]), Ok(()));
}

#[test]
fn a_store_that_keeps_room_for_a_save_caches_no_more_than_its_disk_holds() {
    // Two blocks cached, one in each tier. A store whose disk tier had
    // two chunks, or one, and kept room for its memory tier, would have
    // as many as it may, or one too many.
    let (mut s, x, _io) = store();
    s.cfg.sizes.save = true;
    assert_eq!(s.audit(&x, &[]), Ok(()), "four chunks on disk");
    s.cfg.sizes.disk = 2;
    assert_eq!(s.audit(&x, &[]), Ok(()), "as many as it has chunks");
    s.cfg.sizes.disk = 1;
    assert_eq!(s.audit(&x, &[]).err().map(|b| b.what()), Some(RESERVE));
    s.cfg.sizes.save = false;
    assert_eq!(s.audit(&x, &[]), Ok(()), "no room is kept");
}
