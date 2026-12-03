// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The disk tier's cache files: opened and reserved before the tier is
//! ready, and a tier whose files cannot be had is off, the store going on
//! with its memory alone.

use crate::deck::{self, Deck};
use crate::scripted::{Scripted, Told};
use crate::shelf::Shelf;
use longshore_common::io::extents::Extent;
use longshore_common::io::{Completion, Token};
use longshore_common::sim::{DiskFaults, Faults, PlacedFault, SimIo};
use longshore_s3_cache::store::{DiskFiles, DiskState, FileError, StoreError, StoreEvent};

/// A deck of two chunks and a disk tier of four over `drives` files, not
/// yet opened.
fn closed(drives: u32) -> Deck<Scripted> {
    Deck::closed(deck::sizes(2, 8, (4, drives)), Scripted::default(), 1)
}

/// The deck after its tier went off: at rest, every file closed, and one
/// event that says why.
fn off(d: &mut Deck<Scripted>) -> FileError {
    d.settle();
    assert_eq!(d.s.store.disk_state(), DiskState::Off);
    assert_eq!(d.s.store.disk_files(), 0, "no file is left open");
    match d.take()[..] {
        [StoreEvent::DiskOff { why }] => why,
        ref other => panic!("{other:?}"),
    }
}

#[test]
fn the_cache_files_are_opened_and_reserved_before_the_tier_is_ready() {
    let mut d = closed(2);
    assert_eq!(d.s.store.disk_state(), DiskState::Closed);
    assert!(d.s.store.at_rest());
    assert_eq!(d.start_open(), Ok(()));
    assert_eq!(d.s.store.disk_state(), DiskState::Opening);
    assert!(!d.s.store.at_rest());
    assert_eq!(d.s.store.disk_files(), 2);
    // Each file is opened, then reserved: the tier is ready after both.
    assert!(d.step());
    assert_eq!(d.s.store.disk_state(), DiskState::Opening);
    assert!(d.take().is_empty());
    d.settle();
    assert_eq!(d.s.store.disk_state(), DiskState::Ready);
    assert_eq!(d.take(), [StoreEvent::DiskReady]);
    assert_eq!(d.s.store.disk_files(), 2);
    assert_eq!(d.s.store.next_event(), None);
}

#[test]
fn a_store_planned_with_no_disk_tier_has_none() {
    let mut s: Shelf = Shelf::new(2, 2);
    let mut io = SimIo::new(s.limits, 1, Faults::NONE);
    assert_eq!(s.store.disk_state(), DiskState::None);
    let files = DiskFiles::new(&["tier.cache"]);
    assert_eq!(
        s.store.open_disk(&mut io, &mut s.x, &files),
        Err(StoreError::NoDisk)
    );
    let stray = Completion::new(Token::new(0), 0);
    assert!(!s.store.on_completion(&mut io, &mut s.x, stray));
    s.store.poll(&mut io, &mut s.x);
    assert_eq!(s.store.next_event(), None);
    assert!(s.store.at_rest());
    assert_eq!((s.store.disk_files(), s.store.disk_blocks()), (0, 0));
    let v = s.learn("a", "e", 1).unwrap();
    s.keep("a", v, 0);
    assert_eq!(
        s.store.read(&mut io, &mut s.x, v, 0),
        Err(StoreError::NotOnDisk)
    );
    assert_eq!(s.store.config().tokens(), 0);
}

#[test]
fn the_cache_files_are_opened_once() {
    let mut d = closed(1);
    assert_eq!(d.start_open(), Ok(()));
    assert_eq!(d.start_open(), Err(StoreError::NoDisk), "being opened");
    d.settle();
    assert_eq!(d.start_open(), Err(StoreError::NoDisk), "ready");
    assert_eq!(d.take(), [StoreEvent::DiskReady]);
}

#[test]
fn a_tier_takes_one_file_a_drive_each_its_own() {
    let mut d = closed(2);
    let refused = [
        &["one.cache"][..],
        &["one.cache", "two.cache", "three.cache"],
        &["same.cache", "same.cache"],
    ];
    for paths in refused {
        let opened =
            d.s.store
                .open_disk(&mut d.io, &mut d.s.x, &DiskFiles::new(paths));
        assert_eq!(opened, Err(StoreError::Drives), "{paths:?}");
        assert_eq!(d.s.store.disk_state(), DiskState::Closed);
        assert!(d.s.store.at_rest());
    }
    // Nothing was started: the tier opens as if never asked.
    d.open();
    assert_eq!(d.s.store.disk_state(), DiskState::Ready);
}

#[test]
fn a_path_the_files_cannot_take_turns_the_tier_off() {
    let mut d = closed(2);
    let long = "x".repeat(4000);
    let files = ["good.cache", &long];
    let opened =
        d.s.store
            .open_disk(&mut d.io, &mut d.s.x, &DiskFiles::new(&files));
    assert_eq!(opened, Err(StoreError::Drives));
    // The first file was being opened: it is closed when it has opened.
    assert_eq!(d.s.store.disk_state(), DiskState::Off);
    assert_eq!(off(&mut d), FileError::BadPath);
    assert_eq!(d.start_open(), Err(StoreError::NoDisk), "off for good");
}

#[test]
fn a_file_that_cannot_be_opened_turns_the_tier_off() {
    // The first file's open fails, or the second's: the other is closed.
    for failing in [1, 2] {
        let mut d = closed(2);
        d.io.place_disk_fault(failing, PlacedFault::Fail);
        assert_eq!(d.start_open(), Ok(()));
        let why = off(&mut d);
        assert!(matches!(why, FileError::Io { .. }), "{why:?}");
    }
}

#[test]
fn a_file_that_cannot_be_reserved_turns_the_tier_off() {
    let mut d = closed(2);
    d.io.set_disk_faults(DiskFaults::NONE.with_reserve_refused(1_000_000));
    assert_eq!(d.start_open(), Ok(()));
    // Both reserves fail: the tier says so once.
    assert_eq!(off(&mut d), FileError::NoSpace);
    assert_eq!(d.s.store.next_event(), None);
}

#[test]
fn a_store_whose_tier_is_off_goes_on_with_its_memory() {
    let mut d = closed(1);
    d.io.place_disk_fault(1, PlacedFault::Fail);
    assert_eq!(d.start_open(), Ok(()));
    let _: FileError = off(&mut d);
    let v = d.s.learn("a", "e", 3).unwrap();
    let first = d.keep("a", v, 0);
    let _: Extent = d.keep("a", v, 1);
    // A victim named for disk is dropped, and nothing is evicted ahead.
    let told = d.s.store.policy_mut().take();
    assert_eq!(told, [Told::Admit(0), Told::Admit(1)]);
    d.s.store.policy_mut().next = vec![d.s.number(first)];
    let taken = d.s.take().unwrap();
    assert_eq!(taken.buf(), first.buf());
    assert!(d.s.store.at_rest() && d.s.has(v, 1));
    assert_eq!(d.s.store.disk_blocks(), 0);
}
