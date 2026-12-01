// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a store counts for the program that drives it. Read to report,
//! never to decide: under `--cfg longshore_explore` every count is 0.

use longshore_common::diag::Count;

/// A store's counts since it was built. Each is of blocks unless it says
/// otherwise.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct StoreCounts {
    pub(crate) memory_hits: Count,
    pub(crate) kept: Count,
    pub(crate) uncached: Count,
    pub(crate) dropped: Count,
    pub(crate) demoted: Count,
    pub(crate) demote_failed: Count,
    pub(crate) disk_reads: Count,
    pub(crate) disk_hits: Count,
    pub(crate) disk_read_failed: Count,
    pub(crate) disk_corrupt: Count,
    pub(crate) disk_read_lost: Count,
    pub(crate) promoted: Count,
    pub(crate) disk_dropped: Count,
    pub(crate) invalidated: Count,
    pub(crate) versions: Count,
    pub(crate) paths_given_up: Count,
    pub(crate) restored: Count,
    pub(crate) log_appends: Count,
    pub(crate) saved: Count,
    pub(crate) reloaded: Count,
    pub(crate) log_rewrites: Count,
    pub(crate) log_rewrites_failed: Count,
}

impl StoreCounts {
    /// How many counts a store keeps: the size of a
    /// [`board`](crate::board) that carries them.
    pub const LEN: usize = 22;

    /// The counts as numbers, in the order they are declared: what a
    /// shard posts on a [`board`](crate::board) for another thread.
    #[must_use]
    pub const fn numbers(&self) -> [u64; StoreCounts::LEN] {
        [
            self.memory_hits.get(),
            self.kept.get(),
            self.uncached.get(),
            self.dropped.get(),
            self.demoted.get(),
            self.demote_failed.get(),
            self.disk_reads.get(),
            self.disk_hits.get(),
            self.disk_read_failed.get(),
            self.disk_corrupt.get(),
            self.disk_read_lost.get(),
            self.promoted.get(),
            self.disk_dropped.get(),
            self.invalidated.get(),
            self.versions.get(),
            self.paths_given_up.get(),
            self.restored.get(),
            self.log_appends.get(),
            self.saved.get(),
            self.reloaded.get(),
            self.log_rewrites.get(),
            self.log_rewrites_failed.get(),
        ]
    }

    /// The counts those numbers are: what the thread that reads a board
    /// makes of them.
    #[must_use]
    pub fn from_numbers(numbers: &[u64; StoreCounts::LEN]) -> StoreCounts {
        let mut counts = StoreCounts::default();
        let fields = [
            &mut counts.memory_hits,
            &mut counts.kept,
            &mut counts.uncached,
            &mut counts.dropped,
            &mut counts.demoted,
            &mut counts.demote_failed,
            &mut counts.disk_reads,
            &mut counts.disk_hits,
            &mut counts.disk_read_failed,
            &mut counts.disk_corrupt,
            &mut counts.disk_read_lost,
            &mut counts.promoted,
            &mut counts.disk_dropped,
            &mut counts.invalidated,
            &mut counts.versions,
            &mut counts.paths_given_up,
            &mut counts.restored,
            &mut counts.log_appends,
            &mut counts.saved,
            &mut counts.reloaded,
            &mut counts.log_rewrites,
            &mut counts.log_rewrites_failed,
        ];
        for (field, number) in fields.into_iter().zip(numbers) {
            *field += *number;
        }
        counts
    }

    /// Blocks found in the memory tier: [`super::Store::find`] gave a
    /// chunk.
    #[must_use]
    pub const fn memory_hits(&self) -> u64 {
        self.memory_hits.get()
    }

    /// Blocks kept in the memory tier after they were fetched.
    #[must_use]
    pub const fn kept(&self) -> u64 {
        self.kept.get()
    }

    /// Times no chunk could be had, for a fetch or for a read from disk:
    /// every victim was being read or written. The block is then served
    /// without being cached.
    #[must_use]
    pub const fn uncached(&self) -> u64 {
        self.uncached.get()
    }

    /// Memory victims dropped: those the policy said to drop, and those
    /// it sent to disk that could not go, the tier not being ready, full
    /// with nothing to give up, or writing as much as it writes at once.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped.get()
    }

    /// Memory victims written to the disk tier.
    #[must_use]
    pub const fn demoted(&self) -> u64 {
        self.demoted.get()
    }

    /// Memory victims whose write to the disk tier failed: dropped.
    #[must_use]
    pub const fn demote_failed(&self) -> u64 {
        self.demote_failed.get()
    }

    /// Reads of the disk tier started. Each ends as one of
    /// [`StoreCounts::disk_hits`], [`StoreCounts::disk_read_failed`],
    /// [`StoreCounts::disk_corrupt`] and [`StoreCounts::disk_read_lost`].
    #[must_use]
    pub const fn disk_reads(&self) -> u64 {
        self.disk_reads.get()
    }

    /// Reads of the disk tier that gave the block's bytes.
    #[must_use]
    pub const fn disk_hits(&self) -> u64 {
        self.disk_hits.get()
    }

    /// Reads of the disk tier that failed or came back short: the block
    /// was dropped.
    #[must_use]
    pub const fn disk_read_failed(&self) -> u64 {
        self.disk_read_failed.get()
    }

    /// Reads of the disk tier whose bytes were not the ones written, by
    /// their CRC-32C: a write the drive tore, lost or misdirected without
    /// saying so, or a bit it flipped. The block was dropped, and its
    /// bytes served to nobody.
    #[must_use]
    pub const fn disk_corrupt(&self) -> u64 {
        self.disk_corrupt.get()
    }

    /// Reads of the disk tier whose block was dropped while they were in
    /// flight.
    #[must_use]
    pub const fn disk_read_lost(&self) -> u64 {
        self.disk_read_lost.get()
    }

    /// Blocks moved from the disk tier back to memory.
    #[must_use]
    pub const fn promoted(&self) -> u64 {
        self.promoted.get()
    }

    /// Blocks dropped from a full disk tier as the policy's victims.
    #[must_use]
    pub const fn disk_dropped(&self) -> u64 {
        self.disk_dropped.get()
    }

    /// Blocks dropped, from either tier, because their object changed,
    /// was forgotten, or was given up for another.
    #[must_use]
    pub const fn invalidated(&self) -> u64 {
        self.invalidated.get()
    }

    /// Versions named: objects learned for the first time, or found
    /// changed.
    #[must_use]
    pub const fn versions(&self) -> u64 {
        self.versions.get()
    }

    /// Paths forgotten to make room for another in a full table.
    #[must_use]
    pub const fn paths_given_up(&self) -> u64 {
        self.paths_given_up.get()
    }

    /// Blocks of the disk tier taken back from a log at the start.
    #[must_use]
    pub const fn restored(&self) -> u64 {
        self.restored.get()
    }

    /// Records appended to the disk tier's log.
    #[must_use]
    pub const fn log_appends(&self) -> u64 {
        self.log_appends.get()
    }

    /// Blocks a planned stop wrote from memory to the disk tier. They
    /// are among [`StoreCounts::demoted`] too.
    #[must_use]
    pub const fn saved(&self) -> u64 {
        self.saved.get()
    }

    /// Blocks a start moved back to memory on its own, of those a
    /// planned stop had saved. They are among [`StoreCounts::promoted`]
    /// too.
    #[must_use]
    pub const fn reloaded(&self) -> u64 {
        self.reloaded.get()
    }

    /// Times the disk tier's log was rewritten while the store ran: a
    /// new one, of what the tier keeps, put in the place of one that had
    /// grown.
    #[must_use]
    pub const fn log_rewrites(&self) -> u64 {
        self.log_rewrites.get()
    }

    /// Rewrites of the log that were given up: a step of one failed, and
    /// the log that had grown stayed in use.
    #[must_use]
    pub const fn log_rewrites_failed(&self) -> u64 {
        self.log_rewrites_failed.get()
    }
}
