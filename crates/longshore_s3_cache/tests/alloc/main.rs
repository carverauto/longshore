// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Nothing is allocated after a cache is built: clients are served, cut
//! off by faults and closed, and the cache is stopped, all under an
//! allocator that aborts the process if anything allocates or frees.
//!
//! Its own test binary: the guard is the global allocator here.

use longshore_common::io::alloc_guard::{sealed, Guard};
use longshore_common::sim::{Faults, SimIo};
use longshore_s3_cache::{Event, Stopper};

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

#[cfg(test)]
#[cfg(feature = "tls-core")]
#[path = "../tls/client.rs"]
mod client;
#[cfg(test)]
mod confirm;
#[cfg(test)]
mod fill;
#[cfg(test)]
mod fills;
#[cfg(test)]
#[path = "../common/front.rs"]
#[expect(
    dead_code,
    reason = "shared by the simulator tests and the allocation test; each uses part of it"
)]
mod front;
#[cfg(test)]
mod keys;
#[cfg(test)]
mod modes;
#[cfg(test)]
mod reads;
#[cfg(test)]
#[cfg(feature = "tls-core")]
#[path = "../tls/stage.rs"]
#[expect(
    dead_code,
    reason = "shared by the TLS tests and the allocation test; each uses part of it"
)]
mod stage;
#[cfg(test)]
mod store;
#[cfg(test)]
#[cfg(feature = "tls-core")]
mod tls;
#[cfg(test)]
mod writes;

use peer::End;
use rig::{limits, Rig, DENIED, GET};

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
            rig.start(i, &requests, REQUESTS * DENIED.len());
        }
        serve(&mut rig)
    });
    assert!(served, "{:?} {:?}", rig.broken, rig.peers);
    assert!(rig.peers.iter().all(|p| p.end == Some(End::Whole)));
    assert_eq!(rig.cache.counts().refused(), (CLIENTS * REQUESTS) as u64);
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
                rig.start(i, &requests, REQUESTS * DENIED.len());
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
    let mut rig = Rig::stoppable(io, &config, &limits, &stopper);
    let stopped = sealed(|| {
        // One client served, one left waiting on an open connection.
        rig.start(0, GET, DENIED.len());
        rig.start(1, GET, 2 * DENIED.len());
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
