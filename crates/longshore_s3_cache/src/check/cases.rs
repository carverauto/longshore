// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The checks: reads from the origin, from memory and in a range, a write
//! passed on, a stop; and reads from the disk tier.

use super::fail;
use super::front::{body, get, put, Front, Plan, BLOCK};
use longshore_common::io::{Io, Limits};

/// That `head` is an answer of `status`, or fail naming `what`.
#[track_caller]
fn status(what: &str, head: &str, status: u16) {
    let line = format!("HTTP/1.1 {status} ");
    if !head.starts_with(&line) {
        fail(format_args!("{what}: wanted {status}, got {head:?}"));
    }
}

/// That `got` is `want`, or fail naming `what`.
#[track_caller]
fn same(what: &str, got: &[u8], want: &[u8]) {
    if got != want {
        let at = got.iter().zip(want).position(|(a, b)| a != b);
        fail(format_args!(
            "{what}: {} bytes where {} were wanted, the first difference at {at:?}",
            got.len(),
            want.len()
        ));
    }
}

/// A miss filled from the origin, the same object again from memory
/// without asking it, a range of it, a write passed on to the origin and
/// read back, and a stop.
pub(super) fn reads_and_a_write<IO: Io>(make: &mut impl FnMut(Limits) -> IO, root: &str) {
    let plan = Plan {
        peers: 2,
        chunks: 8,
        disk: None,
    };
    let mut f = Front::new(make, plan, root);
    let bytes = body(1, 3000);
    if f.server.store_object("/obj", &bytes).is_none() {
        fail(format_args!("the origin keeps the object"));
    }
    let miss = f.ask(0, &get("obj", ""));
    status("a miss", &miss.0, 200);
    same("a miss", &miss.1, &bytes);
    let asked = f.server.requests();
    let hit = f.ask(1, &get("obj", ""));
    status("a hit", &hit.0, 200);
    same("a hit", &hit.1, &bytes);
    let range = f.ask(0, &get("obj", "Range: bytes=10-19\r\n"));
    status("a range", &range.0, 206);
    same("a range", &range.1, &bytes[10..20]);
    let counts = f.cache.counts();
    if counts.memory_hits() < 2 || f.server.requests() != asked {
        fail(format_args!(
            "hits from memory: {} of 2, the origin asked {} times more",
            counts.memory_hits(),
            f.server.requests() - asked
        ));
    }
    let written = body(2, 5000);
    let stored = f.ask(1, &put("new", &written));
    status("a write", &stored.0, 200);
    same(
        "the write at the origin",
        f.server.object("/new").unwrap_or_default(),
        &written,
    );
    let back = f.ask(0, &get("new", ""));
    status("the write read back", &back.0, 200);
    same("the write read back", &back.1, &written);
    f.stop();
}

/// A block pushed out of memory to the disk tier by two others, and read
/// back from disk. Whether the tier could be opened: `false` when its file
/// could not (a file system without direct I/O), and nothing was checked.
pub(super) fn from_disk<IO: Io>(make: &mut impl FnMut(Limits) -> IO, root: &str) -> bool {
    let plan = Plan {
        peers: 2,
        chunks: 2,
        disk: Some(8),
    };
    let mut f = Front::new(make, plan, root);
    if let Err(why) = f.disk_ready() {
        eprintln!("the disk tier did not open under {root}: {why:?}; its check left out");
        return false;
    }
    let bytes = body(3, 3 * BLOCK as usize);
    let first = &bytes[..BLOCK as usize];
    let stored = f.server.store_object("/big", first).is_some();
    if !stored || f.server.store_object("/three", &bytes).is_none() {
        fail(format_args!("the origin keeps the objects"));
    }
    let miss = f.ask(0, &get("big", ""));
    status("a miss", &miss.0, 200);
    same("a miss", &miss.1, first);
    // Two other blocks push the first out of memory, to disk.
    for range in ["bytes=0-0", "bytes=65536-65536"] {
        let other = f.ask(1, &get("three", &format!("Range: {range}\r\n")));
        status("another block", &other.0, 206);
    }
    for _ in 0..50 {
        f.step();
    }
    let before = f.cache.counts().disk_hits();
    let hit = f.ask(0, &get("big", ""));
    status("a hit from disk", &hit.0, 200);
    same("a hit from disk", &hit.1, first);
    if f.cache.counts().disk_hits() != before + 1 {
        fail(format_args!("the block was not read from disk"));
    }
    f.stop();
    true
}
