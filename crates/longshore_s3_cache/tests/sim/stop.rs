// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A stop asked from another thread, on the simulator: the backend is
//! woken, the cache finishes what it owes and closes the rest.

use crate::peer::End;
use crate::rig::{limits, Rig, DENIED, GET};
use longshore_common::io::Io;
use longshore_common::sim::{Faults, SimIo};
use longshore_s3_cache::{Event, Stopper};

#[test]
fn a_stop_from_another_thread_ends_the_cache() {
    let (limits, config) = limits(2, 2);
    let mut io = SimIo::new(limits, 9, Faults::NONE);
    let stopper = Stopper::new(io.waker());
    let mut rig = Rig::stoppable(io, &config, &limits, &stopper);
    // One client is answered and done; the other waits for a second
    // answer to a request it never sends.
    rig.start(0, GET, DENIED.len());
    rig.start(1, GET, 2 * DENIED.len());
    for _ in 0..200 {
        assert!(rig.step());
    }
    assert_eq!(rig.peers[0].end, Some(End::Whole));
    assert_eq!(
        (rig.peers[1].end, rig.peers[1].have as usize),
        (None, DENIED.len())
    );
    assert_eq!((rig.cache.open(), rig.woken), (1, 0));
    assert!(rig.cache.next_event().is_none());

    let puller = stopper.clone();
    assert!(std::thread::spawn(move || puller.stop()).join().unwrap());

    let mut stopped = 0;
    for _ in 0..200 {
        assert!(rig.step());
        while let Some(event) = rig.cache.next_event() {
            assert_eq!(event, Event::Stopped);
            stopped += 1;
        }
    }
    assert_eq!(stopped, 1, "told once");
    assert_eq!(rig.woken, 1, "the pull woke the backend");
    assert!(rig.cache.stopping());
    assert_eq!(rig.cache.open(), 0);
    // The idle connection was closed under its client.
    assert_eq!(rig.peers[1].end, Some(End::Finished));
    assert_eq!(rig.received(1), DENIED.as_bytes());
    assert_eq!((rig.broken, rig.unowned), (None, 0));
    let counts = rig.cache.counts();
    assert_eq!((counts.accepted(), counts.closed()), (2, 2));
    assert_eq!((counts.accept_failed(), counts.stray()), (0, 0));
}
