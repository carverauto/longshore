// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Nothing is allocated after a cache is built: clients are served, cut
//! off by faults and closed, and the cache is stopped, all under an
//! allocator that aborts the process if anything allocates or frees.
//!
//! Its own test binary: the guard is the global allocator here.

use longshore_cache::{Event, Stopper};
use longshore_common::io::alloc_guard::{sealed, Guard};
use longshore_common::sim::{Faults, SimIo};

#[cfg(test)]
#[path = "../common/peer.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests, the allocation test and the exploration; each uses part of it"
)]
mod peer;
#[cfg(test)]
#[path = "../common/rig.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests, the allocation test and the exploration; each uses part of it"
)]
mod rig;

use peer::End;
use rig::{limits, Rig, BUSY, GET};

#[global_allocator]
static ALLOC: Guard = Guard;

const CLIENTS: usize = 4;
const REQUESTS: usize = 3;

/// Step a sealed rig until its clients are done and the cache holds no
/// connection; whether it got there.
#[cfg(test)]
fn serve(rig: &mut Rig) -> bool {
    let mut steps = 0;
    while !(rig.settled() && rig.cache.open() == 0) {
        steps += 1;
        if steps > 50_000 || !rig.step() || rig.broken.is_some() {
            return false;
        }
    }
    true
}

#[test]
fn serving_allocates_nothing() {
    let mut rig = Rig::seeded(1, Faults::NONE, CLIENTS as u32, 2);
    let requests = [GET; REQUESTS].concat();
    let served = sealed(|| {
        for i in 0..CLIENTS {
            rig.start(i, &requests, REQUESTS * BUSY.len());
        }
        serve(&mut rig)
    });
    assert!(served, "{:?} {:?}", rig.broken, rig.peers);
    assert!(rig.peers.iter().all(|p| p.end == Some(End::Whole)));
    assert_eq!(rig.cache.counts().busy(), (CLIENTS * REQUESTS) as u64);
}

#[test]
fn serving_under_faults_allocates_nothing() {
    let faults = Faults::NONE
        .with_short_send(200_000)
        .with_partial_recv(200_000)
        .with_delay(100_000)
        .with_reset(30_000)
        .with_connect_refused(50_000);
    let requests = [GET; REQUESTS].concat();
    let (mut whole, mut cut) = (0, 0);
    for seed in 0..50 {
        let mut rig = Rig::seeded(seed, faults, CLIENTS as u32, 2);
        let served = sealed(|| {
            for i in 0..CLIENTS {
                rig.start(i, &requests, REQUESTS * BUSY.len());
            }
            serve(&mut rig)
        });
        assert!(served, "seed {seed}: {:?} {:?}", rig.broken, rig.peers);
        whole += rig
            .peers
            .iter()
            .filter(|p| p.end == Some(End::Whole))
            .count();
        cut += rig
            .peers
            .iter()
            .filter(|p| p.end != Some(End::Whole))
            .count();
    }
    assert!(whole > 50 && cut > 10, "{whole} whole, {cut} cut");
}

#[test]
fn stopping_allocates_nothing() {
    use longshore_common::io::Io;
    let (limits, config) = limits(2, 2);
    let mut io = SimIo::new(limits, 5, Faults::NONE);
    let stopper = Stopper::new(io.waker());
    let mut rig = Rig::stoppable(io, config, &limits, &stopper);
    let stopped = sealed(|| {
        // One client served, one left waiting on an open connection.
        rig.start(0, GET, BUSY.len());
        rig.start(1, GET, 2 * BUSY.len());
        for _ in 0..200 {
            if !rig.step() {
                return false;
            }
        }
        let first = stopper.stop();
        for _ in 0..200 {
            if !rig.step() {
                return false;
            }
            if rig.cache.next_event() == Some(Event::Stopped) {
                return first;
            }
        }
        false
    });
    assert!(stopped, "{:?} {:?}", rig.broken, rig.peers);
    assert_eq!((rig.cache.open(), rig.woken), (0, 1));
}

#[test]
fn a_store_allocates_nothing_after_it_is_built() {
    use longshore_cache::store::{Path, Store, StoreConfig, StoreSizes, BLOCK_MIN};
    use longshore_common::io::Limits;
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
#[cfg(test)]
fn tiered() -> (
    longshore_cache::store::Store,
    longshore_common::io::extents::Extents,
    SimIo,
) {
    use longshore_cache::store::{Store, StoreConfig, StoreSizes, BLOCK_MIN};
    use longshore_common::io::Limits;
    use longshore_common::sim::DiskConfig;
    let sizes = StoreSizes::new(4, 4)
        .with_block(BLOCK_MIN)
        .with_key_max(16)
        .with_disk(8, 2)
        .with_disk_ops(2, 2)
        .with_log()
        .with_save();
    let before = Limits::BASE.with_small_buffer_size(1024);
    let (limits, config) = StoreConfig::plan(before, sizes).unwrap();
    let mut io = SimIo::new(limits, 3, Faults::NONE);
    io.setup_disk(
        DiskConfig::BASE
            .with_max_files(4)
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
#[cfg(test)]
fn happened(c: longshore_cache::store::StoreCounts) {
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
    ];
    for (what, times) in counts {
        assert!(times >= 10, "{what}: {times}, of {c:?}");
    }
    let ended = c.disk_hits() + c.disk_read_failed() + c.disk_corrupt() + c.disk_read_lost();
    assert!(c.disk_reads() - ended <= 1, "{c:?}");
}

/// Run a store whose cache files are being opened until its tier is
/// ready; whether it got there.
#[cfg(test)]
fn ready(
    store: &mut longshore_cache::store::Store,
    x: &mut longshore_common::io::extents::Extents,
    (io, out): (&mut SimIo, &mut longshore_common::io::Completions),
) -> bool {
    use longshore_cache::store::DiskState;
    use longshore_common::io::Io;
    while store.disk_state() == DiskState::Opening {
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
#[cfg(test)]
fn stopped(
    store: &mut longshore_cache::store::Store,
    x: &mut longshore_common::io::extents::Extents,
    (io, out): (&mut SimIo, &mut longshore_common::io::Completions),
) -> bool {
    use longshore_cache::store::StoreEvent;
    use longshore_common::io::Io;
    if store.save(io, x).is_err() {
        return false;
    }
    let mut saved = false;
    while !store.at_rest() {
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
    saved
}

#[test]
fn a_store_with_a_disk_tier_allocates_nothing_after_it_is_built() {
    use longshore_cache::store::{DiskFiles, Path, StoreEvent, BLOCK_MIN};
    use longshore_common::io::{Completions, Io};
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
