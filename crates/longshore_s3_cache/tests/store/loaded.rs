// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A log rewritten under load, with each operation of the run failed in
//! turn: whatever fails, and wherever the rewrite has come to, the store
//! comes to rest and the start after a kill has every block.

use crate::rewriting::{b_is_itself, change, churn, first_rewrite, kept, sizes, MOST};
use crate::saving::cached;
use crate::scripted::Scripted;
use longshore_common::io::extents::Extent;
use longshore_common::sim::PlacedFault;
use longshore_s3_cache::store::{DiskState, Version};

/// The object changes while the log is rewritten, every `every` ticks
/// from tick `first`, so that records are on their way to the old log,
/// to both, and to the new one alone when an operation fails: each
/// operation of the run in turn. Whatever fails, the store comes to
/// rest and the start after a kill has every block.
fn under_load(scan: u32, (every, first): (usize, usize)) {
    let (round, _) = first_rewrite(scan);
    let (mut failed, mut given_up, mut read_only, mut whole) = (0, 0, 0, 0);
    for failing in 1..2_000 {
        let (mut d, v) = kept(MOST, scan);
        let mut versions: Vec<Version> = (0..round).map(|r| churn(&mut d, r)).collect();
        d.io.place_disk_fault(failing, PlacedFault::Fail);
        for tick in 0..12 {
            if tick >= first && (tick - first) % every == 0 {
                versions.push(change(&mut d, versions.len() as u32));
                let spare: Vec<Extent> = core::iter::from_fn(|| d.s.take()).collect();
                for chunk in spare {
                    let _: bool = d.s.release(chunk);
                }
            }
            d.poll();
            let _: bool = d.step();
        }
        d.settle();
        if d.io.disk_fault_counters().placed_fail() == 0 {
            if failed > 0 {
                break;
            }
            continue;
        }
        failed += 1;
        assert!(d.s.store.at_rest(), "operation {failing}");
        let counts = d.s.store.counts();
        if d.s.store.disk_state() == DiskState::ReadOnly {
            read_only += 1;
        } else if counts.log_rewrites_failed() > 0 {
            given_up += 1;
        } else {
            whole += counts.log_rewrites();
        }
        let mut next = d.killed(sizes(MOST, scan), Scripted::default());
        next.open();
        assert!(b_is_itself(&mut next, &versions), "operation {failing}");
        assert_eq!(cached(&mut next, v), [0, 1, 2, 3], "operation {failing}");
    }
    println!(
        "{failed} operations failed: {given_up} given up, {read_only} read-only, {whole} whole"
    );
    assert!(failed >= 15, "{failed} operations failed");
    assert!(given_up >= 3 && read_only >= 3 && whole >= 3);
}

#[test]
fn an_operation_that_fails_under_a_change_a_tick_loses_no_block() {
    under_load(256, (1, 0));
}

#[test]
fn an_operation_that_fails_under_a_change_every_other_tick_loses_no_block() {
    under_load(256, (2, 1));
}

#[test]
fn an_operation_that_fails_under_a_change_every_third_tick_loses_no_block() {
    under_load(256, (3, 2));
}

#[test]
fn an_operation_that_fails_while_the_base_is_written_under_a_change_a_tick_loses_no_block() {
    under_load(1, (1, 0));
}

#[test]
fn an_operation_that_fails_while_the_base_is_written_under_a_change_every_other_tick_loses_no_block(
) {
    under_load(1, (2, 1));
}

#[test]
fn an_operation_that_fails_while_the_base_is_written_under_a_change_every_third_tick_loses_no_block(
) {
    under_load(1, (3, 2));
}
