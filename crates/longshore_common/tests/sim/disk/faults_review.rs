// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A placed failure of a sync loses what it would have covered, as the
//! `sync_fail` rate does; misdirected writes, from a placed fault or the
//! rate, and misdirected reads are noted apart; and a power loss keeps a
//! prefix of an unsynced write's sectors, or with `any_sectors` any of
//! them.

use super::{make_sim, open_path, read_at, rw_create, sync_dir_path, sync_slot, write_fill};
use longshore_common::io::posix::errno::linux::EIO;
use longshore_common::io::{BufId, Completions, FileSlot, Io};
use longshore_common::sim::{DiskFaults, PlacedFault, SimIo};

/// A file `/f` in slot 0, its name durable, with `sectors` sectors of
/// 512 bytes filled with 0x11 and synced: five file operations.
fn synced_file(sim: &mut SimIo, out: &mut Completions, sectors: u32) {
    let slot = FileSlot::new(0);
    assert_eq!(open_path(sim, out, 1, slot, "/f", rw_create()), 0);
    sync_dir_path(sim, out, 2, "/");
    let len = 512 * sectors;
    assert_eq!(
        write_fill(sim, out, 5, slot, 0, len, 0x11),
        len.cast_signed()
    );
    assert_eq!(sync_slot(sim, out, 6, slot), 0);
}

/// The fill of each of the first `sectors` sectors of `/f` after the
/// power is lost: one byte for each, which must fill it whole.
fn sectors_after_power_loss(sim: &mut SimIo, out: &mut Completions, sectors: u32) -> Vec<u8> {
    sim.power_loss();
    let slot = FileSlot::new(0);
    assert_eq!(open_path(sim, out, 20, slot, "/f", rw_create()), 0);
    let len = 512 * sectors;
    assert_eq!(read_at(sim, out, 21, slot, 0, len), len.cast_signed());
    let bytes = sim.buf(BufId::new(2))[..len as usize].to_vec();
    bytes
        .chunks(512)
        .map(|s| {
            assert!(s.iter().all(|&b| b == s[0]), "a sector kept in part");
            s[0]
        })
        .collect()
}

#[test]
fn a_placed_failure_of_a_sync_leaves_its_writes_never_durable() {
    for seed in 1..=16 {
        let mut sim = make_sim(seed, 512, 16, 16 * 1024);
        let mut out = Completions::new(16);
        let slot = FileSlot::new(0);
        synced_file(&mut sim, &mut out, 2);
        assert_eq!(write_fill(&mut sim, &mut out, 7, slot, 0, 1024, 0x22), 1024);
        // The sync is the eighth file operation.
        sim.place_disk_fault(8, PlacedFault::Fail);
        assert_eq!(sync_slot(&mut sim, &mut out, 8, slot), -EIO);
        assert_eq!(sim.disk_fault_counters().placed_fail(), 1);
        // Read back before the power is lost, and not saved by a sync
        // that succeeds after.
        assert_eq!(read_at(&mut sim, &mut out, 9, slot, 0, 1024), 1024);
        assert!(sim.buf(BufId::new(2))[..1024].iter().all(|&b| b == 0x22));
        assert_eq!(sync_slot(&mut sim, &mut out, 10, slot), 0);
        let kept = sectors_after_power_loss(&mut sim, &mut out, 2);
        assert_eq!(kept, [0x11, 0x11], "seed {seed}");
    }
}

#[test]
fn misdirected_writes_and_reads_are_noted_apart() {
    let mut sim = make_sim(3, 512, 16, 16 * 1024);
    let mut out = Completions::new(16);
    let slot = FileSlot::new(0);
    synced_file(&mut sim, &mut out, 4);
    // A write the rate misdirects.
    sim.set_disk_faults(DiskFaults::NONE.with_misdirected_write(1_000_000));
    assert_eq!(write_fill(&mut sim, &mut out, 7, slot, 0, 512, 0x22), 512);
    sim.set_disk_faults(DiskFaults::NONE);
    assert_eq!(sim.misdirected_write_count(), 1);
    let (at, len) = sim.misdirected_write(0).unwrap_or((0, 0));
    assert!(at > 0 && at % 512 == 0 && len == 512, "{at} {len}");
    // A read a placed fault misdirects: the eighth file operation.
    sim.place_disk_fault(8, PlacedFault::MisdirectedRead);
    assert_eq!(read_at(&mut sim, &mut out, 8, slot, 0, 512), 512);
    assert_eq!(sim.misdirected_write_count(), 1);
    assert_eq!(sim.misdirected_read_count(), 1);
    assert_eq!(sim.disk_fault_counters().misdirected_read(), 1);
    assert_eq!(sim.disk_fault_counters().misdirected_write(), 1);
    let (from, read) = sim.misdirected_read(0).unwrap_or((0, 0));
    assert!(from > 0 && from % 512 == 0 && read == 512, "{from} {read}");
    assert_eq!(sim.misdirected_read(1), None);
    // The older accessors count writes alone.
    assert_eq!(sim.misdirected_count(), 1);
    assert_eq!(sim.misdirected(0), Some((at, 512)));
    assert_eq!(sim.misdirected(1), None);
}

/// A placed misdirected read of the whole file has no other place to read
/// from: it reads its own bytes, and is neither noted nor counted.
#[test]
fn a_misdirected_read_with_no_other_place_reads_its_own() {
    let mut sim = make_sim(3, 512, 16, 16 * 1024);
    let mut out = Completions::new(16);
    let slot = FileSlot::new(0);
    synced_file(&mut sim, &mut out, 4);
    assert_eq!(write_fill(&mut sim, &mut out, 7, slot, 0, 512, 0x22), 512);
    sim.place_disk_fault(8, PlacedFault::MisdirectedRead);
    assert_eq!(read_at(&mut sim, &mut out, 8, slot, 0, 2048), 2048);
    let bytes = &sim.buf(BufId::new(2))[..2048];
    assert!(bytes[..512].iter().all(|&b| b == 0x22));
    assert!(bytes[512..].iter().all(|&b| b == 0x11));
    assert_eq!(sim.misdirected_read_count(), 0);
    assert_eq!(sim.misdirected_read(0), None);
    assert_eq!(sim.disk_fault_counters().misdirected_read(), 0);
}

/// What a power loss leaves of an unsynced write of four sectors of
/// 0x22 over four of 0x11, for each of 64 seeds.
fn power_losses(faults: DiskFaults) -> Vec<Vec<u8>> {
    (1..=64)
        .map(|seed| {
            let mut sim = make_sim(seed, 512, 16, 16 * 1024);
            let mut out = Completions::new(16);
            synced_file(&mut sim, &mut out, 4);
            sim.set_disk_faults(faults);
            let slot = FileSlot::new(0);
            assert_eq!(write_fill(&mut sim, &mut out, 7, slot, 0, 2048, 0x22), 2048);
            sectors_after_power_loss(&mut sim, &mut out, 4)
        })
        .collect()
}

/// Whether the sectors kept of the write are a prefix of it.
fn a_prefix(kept: &[u8]) -> bool {
    let new = kept.iter().take_while(|&&b| b == 0x22).count();
    kept[new..].iter().all(|&b| b == 0x11)
}

#[test]
fn a_power_loss_keeps_a_prefix_of_a_writes_sectors_or_with_any_sectors_any() {
    assert!(!DiskFaults::NONE.any_sectors());
    let prefixes = power_losses(DiskFaults::NONE);
    assert!(prefixes.iter().all(|k| a_prefix(k)), "{prefixes:?}");
    let any = power_losses(DiskFaults::NONE.with_any_sectors(true));
    assert!(any.iter().any(|k| !a_prefix(k)), "{any:?}");
    assert!(any.iter().flatten().all(|&b| b == 0x11 || b == 0x22));
}
