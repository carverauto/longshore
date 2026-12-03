// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Lives of a cache, one after another on the same drives. Each is a run
//! of fills, reads, changes and evictions that ends in a planned stop, a
//! planned stop cut short, a kill or a power loss, and is followed by a
//! start in the same boot or the next, which may itself be cut short.
//! On drives that work, and on drives that have every fault at a rate.
//!
//! Whatever came before a start, a block the tier says it read is that
//! block's bytes, a block found in memory is too, and the books agree
//! after every step. On drives that work, a block a start names is
//! there, and what a stop that ended left on disk the start after it has.

use crate::lives::{Lives, Tally, ENDS};
use longshore_common::sim::DiskFaults;

/// Twelve lives from `seed` on drives with `faults`, each ended in turn
/// in each of the ways a life ends.
fn lives(faults: DiskFaults, seed: u64) -> Tally {
    let mut run = Lives::new(faults, seed);
    for life in 0..12 {
        for _ in 0..60 {
            run.act();
        }
        run = run.end(ENDS[(life + seed as usize) % ENDS.len()]);
    }
    run.finish()
}

fn sum(into: &mut Tally, of: &Tally) {
    into.marked += of.marked;
    into.warm += of.warm;
    into.cold += of.cold;
    into.reloaded += of.reloaded;
    into.rewrites += of.rewrites;
    into.rewrites_failed += of.rewrites_failed;
    into.read += of.read;
    into.refused += of.refused;
    into.found += of.found;
    into.cut += of.cut;
    into.off += of.off;
    into.faults += of.faults;
}

#[test]
fn lives_that_end_every_way_leave_starts_that_name_what_is_there() {
    let mut total = Tally::default();
    for seed in 1..=24 {
        sum(&mut total, &lives(DiskFaults::NONE, seed));
    }
    println!("{total:?}");
    assert!(total.marked >= 40, "{total:?}");
    assert!(total.warm >= 60 && total.cold >= 40, "{total:?}");
    assert!(total.reloaded >= 40 && total.cut >= 30, "{total:?}");
    assert!(total.read >= 200 && total.found >= 400, "{total:?}");
    assert_eq!((total.off, total.faults), (0, 0), "{total:?}");
    assert!(total.rewrites >= 100, "{total:?}");
    assert_eq!(total.rewrites_failed, 0, "{total:?}");
}

#[test]
fn lives_on_drives_that_fail_never_give_bytes_that_are_not_the_blocks() {
    let faults = DiskFaults::NONE
        .with_short_write(15_000)
        .with_torn_reported(15_000)
        .with_torn_silent(15_000)
        .with_lost_reported(15_000)
        .with_lost_silent(15_000)
        .with_misdirected_write(15_000)
        .with_read_error(15_000)
        .with_bit_flip(15_000)
        .with_sync_fail(15_000);
    let mut total = Tally::default();
    for seed in 1..=24 {
        sum(&mut total, &lives(faults, seed));
    }
    println!("{total:?}");
    assert!(total.faults >= 100 && total.off >= 5, "{total:?}");
    assert!(total.marked >= 10 && total.warm >= 20, "{total:?}");
    assert!(total.read >= 100 && total.found >= 200, "{total:?}");
    assert!(
        total.rewrites >= 20 && total.rewrites_failed >= 5,
        "{total:?}"
    );
}
