// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The simulated disk as a test sets it up and looks at it: its tables,
//! its fault rates and placed faults, what faults it injected and where
//! it misdirected writes and reads, and a bit flipped on its medium.

use super::disk::{self, DiskConfig, DiskFaultCounters, DiskFaults, PlacedFault};
use super::SimIo;
use crate::io::ENOENT;

impl SimIo {
    /// Preallocate the virtual disk tables. Test setup, so it allocates once.
    pub fn setup_disk(&mut self, cfg: DiskConfig) {
        let files_max = self.limits.files_max;
        self.world_mut().disk = Some(disk::SimDisk::new(cfg, files_max));
    }

    /// Set probabilistic disk fault rates in parts per million.
    pub fn set_disk_faults(&mut self, faults: DiskFaults) {
        self.world_mut().disk_faults = faults;
    }

    /// Place a fault on the `op_num`-th accepted file operation (1-based).
    /// Test setup, so it may allocate.
    pub fn place_disk_fault(&mut self, op_num: u64, fault: PlacedFault) {
        assert!(op_num > 0, "file op_num must be 1-based");
        let placed = &mut self.world_mut().placed_faults;
        if let Some(existing) = placed.iter_mut().find(|e| !e.used && e.op_num == op_num) {
            existing.fault = fault;
            return;
        }
        if let Some(reuse) = placed.iter_mut().find(|e| e.used) {
            *reuse = disk::PlacedEntry {
                op_num,
                fault,
                used: false,
            };
            return;
        }
        placed.push(disk::PlacedEntry {
            op_num,
            fault,
            used: false,
        });
    }

    /// Return counts of injected disk faults.
    pub fn disk_fault_counters(&self) -> DiskFaultCounters {
        self.world().disk_counters
    }

    /// How many writes and reads the disk has misdirected, of both kinds:
    /// what [`misdirected`](Self::misdirected) counts. A test that judges
    /// one kind counts it with
    /// [`misdirected_write_count`](Self::misdirected_write_count) or
    /// [`misdirected_read_count`](Self::misdirected_read_count).
    pub fn misdirected_count(&self) -> u64 {
        self.world()
            .disk
            .as_ref()
            .map_or(0, |disk| disk.misdirected.count())
    }

    /// Where misdirected write or read `n` (from 0, of both kinds in the
    /// order they came) landed or read from in its file, and how many
    /// bytes, while it is among the last eight of either kind.
    pub fn misdirected(&self, n: u64) -> Option<(u64, u64)> {
        self.world().disk.as_ref()?.misdirected.get(n)
    }

    /// How many writes the disk has put elsewhere in their file and
    /// reported done, from a placed [`PlacedFault::MisdirectedWrite`] or
    /// the [`DiskFaults::misdirected_write`] rate.
    pub fn misdirected_write_count(&self) -> u64 {
        self.world()
            .disk
            .as_ref()
            .map_or(0, |disk| disk.misdirected_writes.count())
    }

    /// Where misdirected write `n` (from 0) landed in its file, and how
    /// many bytes, while it is among the last eight writes misdirected.
    /// For a test that judges what they damaged.
    pub fn misdirected_write(&self, n: u64) -> Option<(u64, u64)> {
        self.world().disk.as_ref()?.misdirected_writes.get(n)
    }

    /// How many reads the disk has taken from elsewhere in their file and
    /// reported done, from a placed [`PlacedFault::MisdirectedRead`].
    pub fn misdirected_read_count(&self) -> u64 {
        self.world()
            .disk
            .as_ref()
            .map_or(0, |disk| disk.misdirected_reads.count())
    }

    /// Where misdirected read `n` (from 0) read from in its file, and how
    /// many bytes, while it is among the last eight reads misdirected. For
    /// a test that judges what they brought.
    pub fn misdirected_read(&self, n: u64) -> Option<(u64, u64)> {
        self.world().disk.as_ref()?.misdirected_reads.get(n)
    }

    /// Flip bit `bit` (`0..8`) at `file_off` on the medium itself (durable bytes
    /// and write log alike).
    pub fn corrupt_medium_bit(&mut self, path: &str, file_off: u64, bit: u8) -> Result<(), i32> {
        let Some(disk) = self.world_mut().disk.as_mut() else {
            return Err(-ENOENT);
        };
        disk.corrupt_medium_bit(path.as_bytes(), file_off, bit)
    }
}
