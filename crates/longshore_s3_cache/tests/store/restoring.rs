// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The start after a planned stop: the log is taken back, after a reboot
//! too; its mark is written over before a chunk is written; and what was
//! in memory comes back to it, in the order it was saved, behind every
//! request.

use crate::deck::{self, Deck};
use crate::saving::{cached, chunk, sizes, warm, WHOLE};
use crate::scripted::Scripted;
use crate::shelf;
use longshore_common::io::Io;
use longshore_s3_cache::store::{DiskState, StoreError, StoreEvent, Version};

/// A deck stopped as planned with its four blocks saved in the order of
/// blocks 2, 0, 3, 1; the version they were written at.
pub fn stopped() -> (Deck<Scripted>, Version) {
    let (mut d, v) = warm();
    d.s.store.policy_mut().save_next = vec![chunk(2), chunk(0), chunk(3), chunk(1)];
    assert_eq!(d.save(), Ok(()));
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Saved { blocks: 4 }]);
    (d, v)
}

/// The version the store knows `a` at.
fn version(d: &Deck<Scripted>) -> Version {
    d.s.store.known(shelf::path("a")).unwrap().version()
}

/// Which blocks of `a` are in memory.
pub fn in_memory(d: &mut Deck<Scripted>) -> Vec<u32> {
    let v = version(d);
    (0..4).filter(|block| d.s.has(v, *block)).collect()
}

#[test]
fn a_start_brings_back_to_memory_what_a_stop_saved_in_its_order() {
    let (d, v) = stopped();
    let mut next = d.killed(sizes(), Scripted::default());
    next.open();
    // Four chunks, one left free for a fetch: the three saved first.
    assert_eq!(
        (next.s.store.memory_blocks(), next.s.store.disk_blocks()),
        (3, 1)
    );
    assert_eq!(in_memory(&mut next), [0, 2, 3]);
    let counts = next.s.store.counts();
    assert_eq!(
        (counts.restored(), counts.reloaded(), counts.promoted()),
        (4, 3, 3)
    );
    assert_eq!(counts.disk_reads(), counts.disk_hits());
    assert!(next.take().is_empty(), "nobody asked for them");
    assert_eq!(next.s.x.free_count(), 1);
    // The fourth is on disk, and comes back when it is asked for.
    let again = version(&next);
    let (read, ok) = next.read_back(again, 1);
    assert!(ok && next.holds(read, v, 1, WHOLE));
    assert!(!next.s.release(read), "the store holds it now");
    assert_eq!(cached(&mut next, v), [0, 1, 2, 3]);
    assert_eq!(next.s.store.disk_blocks(), 0);
}

#[test]
fn a_store_serves_what_was_saved_before_it_has_brought_it_back() {
    let (d, v) = stopped();
    let mut next = d.killed(sizes(), Scripted::default());
    next.start_open().unwrap();
    while next.s.store.disk_state() == DiskState::Opening {
        assert!(next.step());
    }
    // Ready, and the first two of the start's own reads in flight: half
    // of what the tier reads at once.
    assert_eq!(next.take(), [StoreEvent::DiskReady]);
    assert_eq!(next.s.store.counts().disk_reads(), 2);
    assert_eq!(next.s.store.memory_blocks(), 0);
    let again = version(&next);
    // A block the start is reading: its read is the request's too.
    let joined = next.read(again, 2).unwrap();
    // And one it has not come to: a read of the request's own.
    let own = next.read(again, 1).unwrap();
    assert_eq!(next.s.store.counts().disk_reads(), 3);
    next.settle();
    let mut events = next.take();
    events.sort_by_key(|event| match event {
        StoreEvent::Read { chunk, .. } => chunk.buf().get(),
        StoreEvent::DiskReady
        | StoreEvent::DiskOff { .. }
        | StoreEvent::DiskReadOnly { .. }
        | StoreEvent::Saved { .. } => 0,
    });
    let mut wanted = [
        StoreEvent::Read {
            chunk: joined,
            ok: true,
        },
        StoreEvent::Read {
            chunk: own,
            ok: true,
        },
    ];
    wanted.sort_by_key(|event| match event {
        StoreEvent::Read { chunk, .. } => chunk.buf().get(),
        StoreEvent::DiskReady
        | StoreEvent::DiskOff { .. }
        | StoreEvent::DiskReadOnly { .. }
        | StoreEvent::Saved { .. } => 0,
    });
    assert_eq!(events, wanted, "an event for each request, and no other");
    assert!(next.holds(joined, v, 2, WHOLE) && next.holds(own, v, 1, WHOLE));
    assert!(!next.s.release(joined) && !next.s.release(own));
    assert_eq!(cached(&mut next, v), [0, 1, 2, 3]);
}

#[test]
fn requests_come_before_the_starts_own_reads() {
    let (d, v) = stopped();
    let mut next = d.killed(sizes(), Scripted::default());
    next.start_open().unwrap();
    while next.s.store.disk_state() == DiskState::Opening {
        assert!(next.step());
    }
    assert_eq!(next.take(), [StoreEvent::DiskReady]);
    assert_eq!(next.s.store.counts().disk_reads(), 2, "blocks 2 and 0");
    let again = version(&next);
    // The start's two reads end; before it looks for more, two requests
    // read the two blocks it has not come to.
    next.io.tick(true, &mut next.out).unwrap();
    while let Some(c) = next.out.pop() {
        assert!(next.s.store.on_completion(&mut next.io, &mut next.s.x, c));
    }
    assert_eq!(next.s.store.memory_blocks(), 2);
    let asked = [next.read(again, 3).unwrap(), next.read(again, 1).unwrap()];
    next.take_events = false;
    next.poll();
    // Two reads in flight are as many as the start reads beside: it
    // begins none, and the blocks come back with the requests' reads.
    assert_eq!(next.s.store.counts().disk_reads(), 4);
    next.take_events = true;
    next.settle();
    assert_eq!(next.take().len(), 2);
    assert_eq!(
        next.s.store.counts().reloaded(),
        2,
        "the two it read itself"
    );
    assert_eq!(next.s.store.counts().promoted(), 4);
    for chunk in asked {
        assert!(!next.s.release(chunk));
    }
    assert_eq!(cached(&mut next, v), [0, 1, 2, 3]);
}

#[test]
fn a_start_with_saved_blocks_still_to_look_at_is_not_at_rest() {
    // A memory tier with room to spare: the start goes on bringing
    // blocks back until it has looked at every one a stop saved.
    let roomy = deck::sizes(8, 8, (8, 2)).with_log().with_save();
    let mut d = Deck::ready(roomy, Scripted::default());
    let v = d.s.learn("a", "etag-a", 4).unwrap();
    let order: Vec<u32> = (0..4)
        .map(|block| {
            let kept = d.keep("a", v, block);
            d.s.number(kept)
        })
        .collect();
    d.s.store.policy_mut().save_next = order;
    assert_eq!(d.save(), Ok(()));
    d.settle();
    assert_eq!(d.take(), [StoreEvent::Saved { blocks: 4 }]);
    let mut next = d.killed(roomy, Scripted::default());
    next.start_open().unwrap();
    while next.s.store.disk_state() == DiskState::Opening {
        assert!(next.step());
    }
    assert_eq!(next.take(), [StoreEvent::DiskReady]);
    let again = version(&next);
    // The start's first two reads end; two requests read the other two
    // blocks, and nobody takes their events: the tier has as many reads
    // open as the start reads beside, and waits.
    next.io.tick(true, &mut next.out).unwrap();
    while let Some(c) = next.out.pop() {
        assert!(next.s.store.on_completion(&mut next.io, &mut next.s.x, c));
    }
    let asked = [next.read(again, 2).unwrap(), next.read(again, 3).unwrap()];
    next.take_events = false;
    next.poll();
    while next.io.tick(true, &mut next.out).is_ok() {
        while let Some(c) = next.out.pop() {
            assert!(next.s.store.on_completion(&mut next.io, &mut next.s.x, c));
        }
        next.poll();
    }
    // Nothing is in flight, and it has two saved blocks still to look at.
    assert_eq!(next.s.store.memory_blocks(), 4);
    assert!(!next.s.store.at_rest(), "it is not done");
    // The events taken, the next poll looks at the two: each is in
    // memory, with the request that read it.
    next.take_events = true;
    next.poll();
    next.settle();
    assert_eq!(next.take().len(), 2);
    assert!(next.s.store.at_rest());
    for chunk in asked {
        assert!(!next.s.release(chunk));
    }
}

#[test]
fn a_second_stop_saves_in_its_own_order_and_ends_the_firsts() {
    let (d, v) = stopped();
    let mut second = d.killed(sizes(), Scripted::default());
    second.open();
    // Blocks 2, 0 and 3 are back in memory; block 1, which the first
    // stop saved last, is on disk still. The second stop has time for
    // one block: block 3.
    assert_eq!(in_memory(&mut second), [0, 2, 3]);
    let w = version(&second);
    let third_block = second.s.find(w, 3).unwrap();
    assert!(!second.s.release(third_block));
    second.s.store.policy_mut().save_next = vec![second.s.number(third_block)];
    assert_eq!(second.save(), Ok(()));
    second.settle();
    assert_eq!(second.take(), [StoreEvent::Saved { blocks: 1 }]);
    let mut third = second.killed(sizes(), Scripted::default());
    third.open();
    // Block 3 comes back, and block 1 does not: it was not in memory
    // when the second stop began, and is a block on disk like any other.
    assert_eq!(in_memory(&mut third), [3]);
    assert_eq!(third.s.store.counts().reloaded(), 1);
    assert_eq!(third.s.store.disk_blocks(), 1);
    let u = version(&third);
    let (read, ok) = third.read_back(u, 1);
    assert!(ok && third.holds(read, v, 1, WHOLE));
    assert!(third.s.release(read), "read, and left on disk");
    assert_eq!(cached(&mut third, v), [1, 3]);
}

#[test]
fn a_stop_that_begins_while_a_start_brings_blocks_back_leaves_them_on_disk() {
    let (d, v) = stopped();
    let mut second = d.killed(sizes(), Scripted::default());
    second.start_open().unwrap();
    while second.s.store.disk_state() == DiskState::Opening {
        assert!(second.step());
    }
    assert_eq!(second.take(), [StoreEvent::DiskReady]);
    // Two of the start's own reads are in flight, and nothing is back.
    assert_eq!(second.s.store.counts().disk_reads(), 2);
    assert_eq!(second.save(), Ok(()));
    second.settle();
    assert_eq!(second.take(), [StoreEvent::Saved { blocks: 0 }]);
    assert_eq!(
        (second.s.store.memory_blocks(), second.s.store.disk_blocks()),
        (0, 4)
    );
    assert_eq!(second.s.store.counts().reloaded(), 0);
    assert_eq!(
        second.s.x.free_count(),
        4,
        "the chunks its reads took are free"
    );
    // The stop saved nothing, so the start after it brings nothing back;
    // every block is there.
    let mut third = second.rebooted(sizes(), Scripted::default());
    third.open();
    assert_eq!(in_memory(&mut third), []);
    assert_eq!(cached(&mut third, v), [0, 1, 2, 3]);
}

#[test]
fn what_was_saved_is_still_brought_back_by_the_start_after_a_kill() {
    let (d, v) = stopped();
    let mut second = d.killed(sizes(), Scripted::default());
    second.start_open().unwrap();
    while second.s.store.disk_state() == DiskState::Opening {
        assert!(second.step());
    }
    // Killed with the first of its own reads in flight: nothing is back.
    assert_eq!(second.s.store.memory_blocks(), 0);
    let mut third = second.killed(sizes(), Scripted::default());
    third.open();
    assert_eq!(in_memory(&mut third), [0, 2, 3]);
    assert_eq!(cached(&mut third, v), [0, 1, 2, 3]);
}

#[test]
fn a_store_that_keeps_no_room_for_a_save_brings_nothing_back() {
    let (d, v) = stopped();
    let plain = deck::sizes(4, 8, (8, 2)).with_log();
    let mut next = d.killed(plain, Scripted::default());
    next.open();
    // The blocks are its disk tier's, like any other.
    assert_eq!(
        (next.s.store.memory_blocks(), next.s.store.disk_blocks()),
        (0, 4)
    );
    assert_eq!(next.s.store.counts().reloaded(), 0);
    let again = version(&next);
    let (chunk, ok) = next.read_back(again, 0);
    assert!(ok && next.holds(chunk, v, 0, WHOLE));
    assert!(next.s.release(chunk), "read, and left on disk");
    assert_eq!(next.read(again, 9), Err(StoreError::NotOnDisk));
}
