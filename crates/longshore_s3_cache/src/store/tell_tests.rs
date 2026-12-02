// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Where entries go, and whether they fit: the room in the log's buffer
//! and in a new log's own chunk, to the byte.

use super::{put, Room};
use crate::store::format::Entry;
use crate::store::logfile::{Step, Stop};
use crate::store::relog::Phase;
use crate::store::tier::DiskState;
use crate::store::{Clock, Store, StoreConfig, StoreSizes, BLOCK_MIN};
use longshore_common::io::extents::Extents;
use longshore_common::io::Limits;

const BLOCK: usize = BLOCK_MIN as usize;
const FREE: Entry<'static> = Entry::Free { chunk: 1 };

/// A store whose tier is ready and whose log runs, with its chunks.
fn store() -> (Store<Clock>, Extents) {
    let sizes = StoreSizes::new(4, 4)
        .with_block(BLOCK_MIN)
        .with_key_max(8)
        .with_disk(4, 2)
        .with_log();
    let before = Limits::BASE.with_small_buffer_size(1024);
    let (limits, config) = StoreConfig::plan(before, sizes).unwrap();
    let (mut s, mut x) = (Store::new(config, &limits), config.extents(&limits));
    let tier = s.tier.as_mut().unwrap();
    tier.state = DiskState::Ready;
    let log = tier.log.as_mut().unwrap();
    log.buffers = [x.take(), x.take()];
    log.re.buffer = x.take();
    log.step = Step::Run;
    (s, x)
}

#[test]
fn entries_are_written_only_where_all_of_them_fit() {
    let mut out = [0u8; 12];
    // Two entries of five bytes each: into ten bytes, and into more.
    assert_eq!(put(&mut out[..10], &[FREE, FREE]), Some(10));
    assert_eq!(put(&mut out, &[FREE, FREE]), Some(10));
    assert_eq!(out[..5], out[5..10]);
    // Into nine they do not go, and nothing counts as written.
    assert_eq!(put(&mut out[..9], &[FREE, FREE]), None);
    assert_eq!(put(&mut out[..0], &[]), Some(0));
}

#[test]
fn entries_fit_if_they_fit_in_each_place_they_go_to() {
    let (s, _) = store();
    let log = s.tier.as_ref().unwrap().log.as_ref().unwrap();
    let room = Room {
        buffer: log.buffers[0].unwrap(),
        at: 8,
        room: 10,
        beside: log.re.buffer,
        at_beside: 8,
        room_beside: 5,
    };
    assert!(room.fits(&[FREE, FREE], None));
    assert!(!room.fits(&[FREE, FREE, FREE], None));
    // What goes to the new log's chunk too must fit there.
    assert!(room.fits(&[FREE, FREE], Some(&[FREE])));
    assert!(!room.fits(&[FREE, FREE], Some(&[FREE, FREE])));
    assert!(!room.fits(&[FREE, FREE, FREE], Some(&[FREE])));
}

#[test]
fn the_room_is_what_is_left_of_each_chunk_behind_its_records_head() {
    let (mut s, _) = store();
    let log = |of: &mut Store<Clock>, change: &dyn Fn(&mut crate::store::logfile::Log)| {
        change(of.tier.as_mut().unwrap().log.as_mut().unwrap());
    };
    let chunks = s.tier.as_ref().unwrap().log.as_ref().unwrap();
    let (buffer, own) = (chunks.buffers[1], chunks.re.buffer);
    log(&mut s, &|l| (l.filling, l.fill) = (1, 5));
    let alone = s.log_room().unwrap();
    assert_eq!(
        (Some(alone.buffer), alone.at, alone.room),
        (buffer, 13, BLOCK - 13)
    );
    assert_eq!(alone.beside, None, "no log is written beside this one");
    // While a new log's base is written, its chunk too: the half being
    // filled.
    log(&mut s, &|l| {
        (l.re.phase, l.re.half, l.re.fill) = (Phase::Base, 1, 3)
    });
    let beside = s.log_room().unwrap();
    assert_eq!(beside.beside, own);
    assert_eq!(
        (beside.at_beside, beside.room_beside),
        (BLOCK / 2 + 11, BLOCK / 2 - 11)
    );
    // Once every record goes to both there is one place again.
    log(&mut s, &|l| l.re.phase = Phase::Both);
    assert_eq!(s.log_room().unwrap().beside, None);
}

#[test]
fn a_log_that_is_said_nothing_has_no_room() {
    for state in [DiskState::Off, DiskState::ReadOnly, DiskState::Stopped] {
        let (mut s, _) = store();
        s.tier.as_mut().unwrap().state = state;
        assert!(s.log_room().is_none(), "{state:?}");
    }
    for step in [Step::Idle, Step::Replay, Step::Rename] {
        let (mut s, _) = store();
        s.tier.as_mut().unwrap().log.as_mut().unwrap().step = step;
        assert!(s.log_room().is_none(), "{step:?}");
    }
    let (mut s, _) = store();
    s.tier.as_mut().unwrap().log.as_mut().unwrap().step = Step::Base;
    assert!(s.log_room().is_some(), "a new log being written at a start");
    // A stop under way changes nothing of where entries go.
    s.tier.as_mut().unwrap().log.as_mut().unwrap().stop = Stop::Saving;
    assert!(s.log_room().is_some());
}
