// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The simulated disk as a test sets it up and looks at it: its tables,
//! its fault rates and placed faults, what faults it injected and where
//! it misdirected writes and reads, the writes it made durable for want of
//! room, and a bit flipped on its medium.

use super::disk::errno;
use super::SimIo;
use longshore_common::io::ENOENT;
use ultrastate_sim::{Disk, DiskConfig, DiskFaultCounters, DiskFaults, PlacedFault};

/// Whether `LONGSHORE_DIGEST_CHECK` is set: every digest the disk keeps of
/// a file is then compared with a fresh one each time it is used.
fn checking() -> bool {
    std::env::var_os("LONGSHORE_DIGEST_CHECK").is_some()
}

impl SimIo {
    /// Set the disk up with the tables `cfg` asks for, and a handle for each
    /// of the engine's file slots. Test setup, so it allocates once.
    pub fn setup_disk(&mut self, cfg: DiskConfig) {
        let files_max = self.limits().files_max();
        let cfg = cfg
            .with_handles(files_max)
            .with_check_digests(cfg.check_digests() || checking());
        let w = self.world_mut();
        let mut disk = Disk::new(cfg);
        disk.set_faults(w.disk_faults);
        w.disk = Some(disk);
    }

    /// Set probabilistic disk fault rates in parts per million.
    pub fn set_disk_faults(&mut self, faults: DiskFaults) {
        let w = self.world_mut();
        w.disk_faults = faults;
        if let Some(disk) = w.disk.as_mut() {
            disk.set_faults(faults);
        }
    }

    /// Place a fault on the `op_num`-th accepted file operation (1-based).
    ///
    /// # Panics
    ///
    /// Without a disk (see [`setup_disk`](Self::setup_disk)), if `op_num`
    /// is 0, or if as many faults as the disk has room for wait to strike.
    pub fn place_disk_fault(&mut self, op_num: u64, fault: PlacedFault) {
        let disk = self.world_mut().disk.as_mut();
        assert!(disk.is_some(), "a fault is placed on a disk that is set up");
        if let Some(disk) = disk {
            disk.place(op_num, fault);
        }
    }

    /// Return counts of injected disk faults.
    pub fn disk_fault_counters(&self) -> DiskFaultCounters {
        self.world()
            .disk
            .as_ref()
            .map_or_else(DiskFaultCounters::default, Disk::counters)
    }

    /// How many changes to files, writes among them, the disk made durable
    /// because its list of unsynced ones was full: a power loss can no
    /// longer undo them. Counted in every build.
    pub fn forced_writes(&self) -> u64 {
        self.world().disk.as_ref().map_or(0, Disk::forced_writes)
    }

    /// How many changes to directories the disk settled because its list
    /// of unsynced ones was full. Counted in every build.
    pub fn forced_dir_changes(&self) -> u64 {
        self.world()
            .disk
            .as_ref()
            .map_or(0, Disk::forced_dir_changes)
    }

    /// How many writes the disk has put elsewhere in their file and
    /// reported done, from a placed [`PlacedFault::MisdirectedWrite`] or
    /// the [`DiskFaults::misdirected_write`] rate.
    pub fn misdirected_write_count(&self) -> u64 {
        self.world()
            .disk
            .as_ref()
            .map_or(0, Disk::misdirected_writes)
    }

    /// Where misdirected write `n` (from 0) landed in its file, and how
    /// many bytes, while it is among the last eight writes misdirected.
    /// For a test that judges what they damaged.
    pub fn misdirected_write(&self, n: u64) -> Option<(u64, u64)> {
        self.world().disk.as_ref()?.misdirected_write(n)
    }

    /// How many reads the disk has taken from elsewhere in their file and
    /// reported done, from a placed [`PlacedFault::MisdirectedRead`].
    pub fn misdirected_read_count(&self) -> u64 {
        self.world()
            .disk
            .as_ref()
            .map_or(0, Disk::misdirected_reads)
    }

    /// Where misdirected read `n` (from 0) read from in its file, and how
    /// many bytes, while it is among the last eight reads misdirected. For
    /// a test that judges what they brought.
    pub fn misdirected_read(&self, n: u64) -> Option<(u64, u64)> {
        self.world().disk.as_ref()?.misdirected_read(n)
    }

    /// Flip bit `bit` (`0..8`) at `file_off` on the medium itself (durable bytes
    /// and write log alike).
    pub fn corrupt_medium_bit(&mut self, path: &str, file_off: u64, bit: u8) -> Result<(), i32> {
        let Some(disk) = self.world_mut().disk.as_mut() else {
            return Err(-ENOENT);
        };
        disk.flip_bit(path.as_bytes(), file_off, bit).map_err(errno)
    }
}
