// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Public configuration, fault rates, placed faults, and counters for [`super::SimDisk`].

use super::Chooser;
use crate::diag::Count;

/// Preallocated capacities for [`super::super::SimIo::setup_disk`].
#[derive(Clone, Copy, Debug)]
pub struct DiskConfig {
    pub(crate) max_files: u32,
    pub(crate) max_dirs: u32,
    pub(crate) max_bytes_per_file: usize,
    pub(crate) max_name_len: usize,
    pub(crate) write_log_entries: u32,
    pub(crate) write_log_bytes: usize,
    pub(crate) read_error_sectors: u32,
    pub(crate) sector_size: u32,
}

impl DiskConfig {
    /// Zeroed base configuration for struct-update construction.
    pub const BASE: Self = Self {
        max_files: 0,
        max_dirs: 0,
        max_bytes_per_file: 0,
        max_name_len: 0,
        write_log_entries: 0,
        write_log_bytes: 0,
        read_error_sectors: 0,
        sector_size: 512,
    };

    pub(super) fn validate(&self) {
        assert!(
            self.sector_size == 512 || self.sector_size == 4096,
            "DiskConfig::sector_size must be 512 or 4096"
        );
        let total_inodes = (self.max_files as usize)
            .checked_add(self.max_dirs as usize)
            .and_then(|n| n.checked_add(1));
        assert!(total_inodes.is_some(), "DiskConfig inode count overflow");
        assert!(
            (self.max_files as usize)
                .checked_mul(self.max_bytes_per_file)
                .is_some(),
            "DiskConfig file_data size overflow"
        );
        assert!(
            total_inodes
                .and_then(|n| n.checked_mul(self.max_name_len))
                .is_some(),
            "DiskConfig name_bytes size overflow"
        );
    }
}

impl Default for DiskConfig {
    fn default() -> Self {
        Self::BASE
    }
}

/// Fault probabilities for simulated disk operations, in parts per million,
/// and one switch, [`DiskFaults::any_sectors`], for what a power loss keeps.
///
/// Every rate defaults to `0`, which skips the PRNG (`Prng::chance`) so
/// existing traces do not change; the switch defaults to off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DiskFaults {
    pub(crate) short_write: u32,
    pub(crate) torn_reported: u32,
    pub(crate) torn_silent: u32,
    pub(crate) lost_reported: u32,
    pub(crate) lost_silent: u32,
    pub(crate) misdirected_write: u32,
    pub(crate) read_error: u32,
    pub(crate) bit_flip: u32,
    pub(crate) sync_fail: u32,
    pub(crate) reserve_refused: u32,
    pub(crate) punch_refused: u32,
    pub(crate) any_sectors: bool,
}

/// Fault placed on a specific file operation by its submission-time sequence number.
///
/// A write that lies within one sector has no sector boundary to be cut
/// at: [`PlacedFault::TornReported`] and [`PlacedFault::TornSilent`] then
/// write nothing (the first returns `-EIO`, the second the requested
/// length, as a silent lost write), and [`PlacedFault::ShortWrite`] writes
/// it whole and returns its length, as if no fault were placed. The rates
/// of [`DiskFaults`] behave the same: a torn write of one sector writes
/// nothing, and `short_write` is not rolled for it.
///
/// On a sync every kind but [`PlacedFault::FailAfter`] is
/// [`PlacedFault::Fail`]: the sync returns `-EIO` and the file's writes it
/// would have covered are never made durable, as the
/// [`DiskFaults::sync_fail`] rate does (Linux marks the dirty pages clean
/// after a failed writeback). [`PlacedFault::FailAfter`] on a sync takes
/// effect, making those writes durable, and then returns `-EIO`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlacedFault {
    /// Fail before taking effect, returning `-EIO`. Models an immediate device I/O error.
    Fail,
    /// Take effect normally, then return `-EIO`. Models a lost or errored completion after commit.
    FailAfter,
    /// Cut a write at a sector boundary and return the written count. Models a short `write(2)`.
    /// A write within one sector is written whole.
    ShortWrite,
    /// Write a sector-aligned prefix and return `-EIO`. Models a reported torn write.
    /// A write within one sector writes nothing.
    TornReported,
    /// Write a sector-aligned prefix and return the requested length. Models a silent torn write.
    /// A write within one sector writes nothing.
    TornSilent,
    /// Write nothing and return `-EIO`. Models a reported lost write.
    LostReported,
    /// Write nothing and return the requested length. Models a silent lost write.
    LostSilent,
    /// Write to another sector-aligned offset in the file and return success. Models a misdirected write.
    MisdirectedWrite,
    /// Read from another sector-aligned offset in the file and return
    /// success: bytes that were written, and verify, but lie elsewhere.
    /// Models a misdirected read. On an operation that is no read it is
    /// [`PlacedFault::Fail`].
    MisdirectedRead,
}

/// Zero-allocation counters of injected disk faults: diagnostics, each a
/// [`Count`], so none under `--cfg longshore_explore`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskFaultCounters {
    pub(crate) short_write: Count,
    pub(crate) torn_reported: Count,
    pub(crate) torn_silent: Count,
    pub(crate) lost_reported: Count,
    pub(crate) lost_silent: Count,
    pub(crate) misdirected_write: Count,
    pub(crate) misdirected_read: Count,
    pub(crate) read_error: Count,
    pub(crate) bit_flip: Count,
    pub(crate) sync_fail: Count,
    pub(crate) reserve_refused: Count,
    pub(crate) punch_refused: Count,
    pub(crate) placed_fail: Count,
    pub(crate) placed_fail_after: Count,
}

/// Where the last misdirected operations of one kind went, each its
/// offset in its file and its length, and how many there have been.
#[derive(Clone, Copy)]
pub(in crate::sim::simio) struct Misplaced {
    at: [(u64, u64); 8],
    count: u64,
}

impl Misplaced {
    pub(in crate::sim::simio) const NONE: Self = Self {
        at: [(0, 0); 8],
        count: 0,
    };

    /// Note one more, at `off`, of `len` bytes.
    pub(in crate::sim::simio) fn note(&mut self, off: u64, len: u64) {
        let kept = self.at.len() as u64;
        self.at[(self.count % kept) as usize] = (off, len);
        self.count += 1;
    }

    /// How many there have been.
    pub(in crate::sim::simio) fn count(&self) -> u64 {
        self.count
    }

    /// The `n`-th (from 0), while it is among the last eight.
    pub(in crate::sim::simio) fn get(&self, n: u64) -> Option<(u64, u64)> {
        let kept = self.at.len() as u64;
        let recent = n < self.count && self.count - n <= kept;
        recent.then(|| self.at[(n % kept) as usize])
    }
}

#[derive(Clone, Copy, Hash)]
pub(in crate::sim::simio) struct PlacedEntry {
    pub(in crate::sim::simio) op_num: u64,
    pub(in crate::sim::simio) fault: PlacedFault,
    pub(in crate::sim::simio) used: bool,
}

pub(in crate::sim::simio) struct DiskFaultCtx<'a> {
    pub(in crate::sim::simio) faults: &'a DiskFaults,
    pub(in crate::sim::simio) placed: &'a mut [PlacedEntry],
    pub(in crate::sim::simio) counters: &'a mut DiskFaultCounters,
    pub(in crate::sim::simio) rng: &'a mut Chooser,
}
