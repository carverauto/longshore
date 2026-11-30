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
