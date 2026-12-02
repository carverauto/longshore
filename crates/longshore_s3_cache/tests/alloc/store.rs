// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Nothing is allocated after a store is built: with its memory tier
//! alone, with a disk tier and its log through a planned stop, and at the
//! start after one.

use longshore_common::io::alloc_guard::sealed;
use longshore_common::sim::{Faults, SimIo};

#[test]
fn a_store_allocates_nothing_after_it_is_built() {
    use longshore_common::io::Limits;
    use longshore_s3_cache::store::{Path, Store, StoreConfig, StoreSizes, BLOCK_MIN};
    let sizes = StoreSizes::new(8, 4).with_block(BLOCK_MIN).with_key_max(16);
    let (limits, config) = StoreConfig::plan(Limits::BASE, sizes).unwrap();
    let mut store = Store::new(config, &limits);
    let mut x = config.extents(&limits);
    let size = 40 * u64::from(BLOCK_MIN);
    // Objects learned anew, blocks fetched over each other, read, evicted
    // and forgotten, in a tier and a table too small for them.
    let ok = sealed(|| {
        let keys: [&[u8]; 6] = [b"a", b"b", b"c", b"d", b"e", b"f"];
        let mut found = 0u32;
        for round in 0..2_000u32 {
            let path = Path::new(0, keys[(round % 6) as usize]);
            let etag: &[u8] = if round % 97 < 90 { b"one" } else { b"two" };
            let Ok(version) = store.learn(&mut x, path, (etag, size), u64::from(round)) else {
                continue;
            };
            let block = (round * 7) % 40;
            // Fetched if it is not cached, then read.
            if let Some(chunk) = store.take(&mut x) {
                let _: Option<()> = store.insert(&mut x, path, (version, block), chunk).ok();
                let _: bool = store.release(&mut x, chunk);
            }
            if let Some(chunk) = store.find(&mut x, version, block) {
                found += 1;
                let _: bool = store.release(&mut x, chunk);
            }
            if round % 211 == 0 {
                let _: bool = store.forget(&mut x, path);
            }
            if let Err(broken) = store.audit(&x, &[]) {
                return Err((round, broken.what()));
            }
        }
        Ok(found)
    });
    assert!(ok.is_ok_and(|found| found > 0), "{ok:?}");
    assert!(store.memory_blocks() > 0);
}

/// A store of four chunks with a disk tier of eight over two drives that
/// keeps a log, the hold counts of its chunks and the simulator its files
/// are on.
fn tiered() -> (
    longshore_s3_cache::store::Store,
    longshore_common::io::extents::Extents,
    SimIo,
) {
    use longshore_common::io::Limits;
    use longshore_common::sim::DiskConfig;
    use longshore_s3_cache::store::{Store, StoreConfig, StoreSizes, BLOCK_MIN};
    let sizes = StoreSizes::new(4, 4)
        .with_block(BLOCK_MIN)
        .with_key_max(16)
        .with_disk(8, 2)
        .with_disk_ops(2, 2)
        .with_log()
        // Short enough to be rewritten many times in a run.
        .with_log_most(512)
        .with_save();
    let before = Limits::BASE.with_small_buffer_size(1024);
    let (limits, config) = StoreConfig::plan(before, sizes).unwrap();
    let mut io = SimIo::new(limits, 3, Faults::NONE);
    io.setup_disk(
        DiskConfig::BASE
            // A log renamed over is kept until its directory is synced.
            .with_max_files(256)
            .with_max_dirs(1)
            .with_max_bytes_per_file(1 << 20)
            .with_max_name_len(32)
            .with_sector_size(4096),
    );
    (Store::new(config, &limits), config.extents(&limits), io)
}

/// Each of these happened, many times: hits in memory and on disk,
/// fills, demotions, promotions, evictions, objects that changed, and
/// appends to the log; and every read from disk that was started ended.
fn happened(c: longshore_s3_cache::store::StoreCounts) {
    let counts = [
        ("memory_hits", c.memory_hits()),
        ("kept", c.kept()),
        ("dropped", c.dropped()),
        ("demoted", c.demoted()),
        ("disk_hits", c.disk_hits()),
        ("promoted", c.promoted()),
        ("invalidated", c.invalidated()),
        ("versions", c.versions()),
        ("log_appends", c.log_appends()),
        ("log_rewrites", c.log_rewrites()),
    ];
    for (what, times) in counts {
        assert!(times >= 10, "{what}: {times}, of {c:?}");
    }
    let ended = c.disk_hits() + c.disk_read_failed() + c.disk_corrupt() + c.disk_read_lost();
    assert!(c.disk_reads() - ended <= 1, "{c:?}");
}

/// Ticks a start or a stop is given: neither takes a hundredth of it.
const TICKS_MOST: u32 = 5_000;

/// Run a store whose cache files are being opened until its tier is
/// ready; whether it got there.
fn ready(
    store: &mut longshore_s3_cache::store::Store,
    x: &mut longshore_common::io::extents::Extents,
    (io, out): (&mut SimIo, &mut longshore_common::io::Completions),
) -> bool {
    use longshore_common::io::Io;
    use longshore_s3_cache::store::DiskState;
    // A start is a few dozen ticks: one that takes thousands never ends.
    for _ in 0..TICKS_MOST {
        if store.disk_state() != DiskState::Opening {
            break;
        }
        if io.tick(true, out).is_err() {
            return false;
        }
        while let Some(c) = out.pop() {
            let _: bool = store.on_completion(io, x, c);
        }
        store.poll(io, x);
    }
    store.disk_state() == DiskState::Ready
}

/// Begin a planned stop of `store` and run it to its end; whether it
/// ended with its mark.
fn stopped(
    store: &mut longshore_s3_cache::store::Store,
    x: &mut longshore_common::io::extents::Extents,
    (io, out): (&mut SimIo, &mut longshore_common::io::Completions),
) -> bool {
    use longshore_common::io::Io;
    use longshore_s3_cache::store::StoreEvent;
    if store.save(io, x).is_err() {
        return false;
    }
    let mut saved = false;
    for _ in 0..TICKS_MOST {
        if store.at_rest() {
            break;
        }
        if io.tick(true, out).is_err() {
            return false;
        }
        while let Some(c) = out.pop() {
            let _: bool = store.on_completion(io, x, c);
        }
        store.poll(io, x);
        while let Some(event) = store.next_event() {
            saved |= matches!(event, StoreEvent::Saved { .. });
        }
    }
    saved && store.at_rest()
}

#[test]
fn a_store_with_a_disk_tier_allocates_nothing_after_it_is_built() {
    use longshore_common::io::{Completions, Io};
    use longshore_s3_cache::store::{DiskFiles, Path, StoreEvent, BLOCK_MIN};
    let (mut store, mut x, mut io) = tiered();
    let mut out = Completions::new(32);
    let size = 6 * u64::from(BLOCK_MIN);
    // The files opened and a log started, then objects learned anew,
    // blocks fetched, read from memory and from disk, sent to disk, moved
    // back and evicted, each said to the log, in tiers too small for
    // them.
    let ok = sealed(|| {
        let files = DiskFiles::new(&["/one.cache", "/two.cache"]);
        let files = files.with_log("/tier.log", [1; 16], [2; 16]);
        if store.open_disk(&mut io, &mut x, &files).is_err() {
            return Err((0, "the files were not opened"));
        }
        // The log is this store's to start before it learns anything.
        if !ready(&mut store, &mut x, (&mut io, &mut out)) {
            return Err((0, "the tier was never ready"));
        }
        let keys: [&[u8]; 3] = [b"a", b"b", b"c"];
        // The chunk a read is filling, held here until its event.
        let mut reading = None;
        let (mut found, mut read) = (0u32, 0u32);
        let mut dice = 0x2545_f491_4f6c_dd1du64;
        for round in 0..3_000u32 {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            // A few blocks asked for again and again, the rest now and
            // then: some stay in memory, some go to disk and come back.
            let pick = (dice % 18) as u32;
            let pick = if dice >> 32 & 3 == 0 { pick } else { pick % 5 };
            let path = Path::new(0, keys[(pick % 3) as usize]);
            let etag: &[u8] = if round % 997 < 900 { b"one" } else { b"two" };
            let Ok(version) = store.learn(&mut x, path, (etag, size), u64::from(round)) else {
                continue;
            };
            let block = pick / 3;
            if let Some(chunk) = store.find(&mut x, version, block) {
                found += 1;
                let _: bool = store.release(&mut x, chunk);
            } else if reading.is_none() && store.disk_blocks() > 0 {
                reading = store.read(&mut io, &mut x, version, block).ok();
            } else if let Some(chunk) = store.take(&mut x) {
                let _: Option<()> = store.insert(&mut x, path, (version, block), chunk).ok();
                let _: bool = store.release(&mut x, chunk);
            }
            // What the round sent on its way to disk starts, then a tick.
            store.poll(&mut io, &mut x);
            if !store.at_rest() && io.tick(true, &mut out).is_err() {
                return Err((round, "the simulator can go no further"));
            }
            while let Some(c) = out.pop() {
                let _: bool = store.on_completion(&mut io, &mut x, c);
            }
            store.poll(&mut io, &mut x);
            while let Some(event) = store.next_event() {
                if let (StoreEvent::Read { ok, .. }, Some(chunk)) = (event, reading.take()) {
                    read += u32::from(ok);
                    let _: bool = store.release(&mut x, chunk);
                }
            }
            if let Err(broken) = store.audit(&x, reading.as_slice()) {
                return Err((round, broken.what()));
            }
        }
        // And a planned stop: what is in memory written, every file and
        // directory synced, the log marked.
        if let Some(chunk) = reading.take() {
            let _: bool = store.release(&mut x, chunk);
        }
        if !stopped(&mut store, &mut x, (&mut io, &mut out)) {
            return Err((0, "the stop ended with no mark"));
        }
        Ok((found, read))
    });
    assert!(
        ok.is_ok_and(|(found, read)| found > 100 && read > 20),
        "{ok:?}"
    );
    happened(store.counts());
}

#[test]
fn a_start_after_a_planned_stop_allocates_nothing() {
    use longshore_common::io::{Completions, Io};
    use longshore_s3_cache::store::{DiskFiles, Path, StoreEvent, BLOCK_MIN};
    let (mut store, mut x, mut io) = tiered();
    let mut out = Completions::new(32);
    let drives = ["/one.cache", "/two.cache"];
    // A run that keeps three blocks in memory and stops as planned.
    let first = DiskFiles::new(&drives).with_log("/tier.log", [1; 16], [2; 16]);
    store.open_disk(&mut io, &mut x, &first).unwrap();
    assert!(ready(&mut store, &mut x, (&mut io, &mut out)));
    let path = Path::new(0, b"a");
    let size = 3 * u64::from(BLOCK_MIN);
    let version = store.learn(&mut x, path, (b"one", size), 1).unwrap();
    for block in 0..3 {
        let chunk = store.take(&mut x).unwrap();
        store.insert(&mut x, path, (version, block), chunk).unwrap();
        assert!(!store.release(&mut x, chunk));
    }
    assert!(stopped(&mut store, &mut x, (&mut io, &mut out)));
    assert_eq!(store.counts().saved(), 3);
    io.process_exit();
    // The start after it, in another boot: the log taken back, its mark
    // written over and synced, a new log written, and the saved blocks
    // read back into memory.
    let (mut next, mut nx, _) = tiered();
    let ok = sealed(|| {
        let files = DiskFiles::new(&drives).with_log("/tier.log", [7; 16], [3; 16]);
        if next.open_disk(&mut io, &mut nx, &files).is_err() {
            return Err("the files were not opened");
        }
        if !ready(&mut next, &mut nx, (&mut io, &mut out)) {
            return Err("the tier was never ready");
        }
        for _ in 0..TICKS_MOST {
            if next.at_rest() {
                break;
            }
            if io.tick(true, &mut out).is_err() {
                return Err("the simulator can go no further");
            }
            while let Some(c) = out.pop() {
                let _: bool = next.on_completion(&mut io, &mut nx, c);
            }
            next.poll(&mut io, &mut nx);
            // That the tier is ready, and no read: nobody asked for one.
            while let Some(event) = next.next_event() {
                if event != StoreEvent::DiskReady {
                    return Err("an event nobody asked for");
                }
            }
        }
        if !next.at_rest() {
            return Err("the start never came to rest");
        }
        next.audit(&nx, &[]).map_err(|broken| broken.what())
    });
    assert_eq!(ok, Ok(()));
    let counts = next.counts();
    assert_eq!((counts.restored(), counts.reloaded()), (3, 3), "{counts:?}");
    assert_eq!((next.memory_blocks(), next.disk_blocks()), (3, 0));
}
