// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Placement: which blocks stay. The store is the mechanism, and keeps no
//! record of what was read; a policy is told of it and decides.

/// What becomes of a block a policy evicts from memory.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Fate {
    /// It is forgotten: the next read fetches it.
    Drop,
    /// It moves to the disk tier, where there is one.
    Demote,
}

/// A memory chunk a policy evicts, and what becomes of its block.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct MemoryVictim {
    chunk: u32,
    fate: Fate,
}

impl MemoryVictim {
    /// Evict memory chunk `chunk`, its block to `fate`.
    #[must_use]
    pub const fn new(chunk: u32, fate: Fate) -> MemoryVictim {
        MemoryVictim { chunk, fate }
    }

    /// The chunk.
    #[must_use]
    pub const fn chunk(&self) -> u32 {
        self.chunk
    }

    /// What becomes of its block.
    #[must_use]
    pub const fn fate(&self) -> Fate {
        self.fate
    }
}

/// Decides which blocks stay in a store. Chunks are named by their number
/// in the tier, from 0. A policy keeps what it wants of what it is told,
/// and allocates nothing after it is built.
pub trait Placement {
    /// The block in memory chunk `chunk` was read.
    fn on_memory_hit(&mut self, chunk: u32);

    /// Memory chunk `chunk` took a block.
    fn on_memory_admit(&mut self, chunk: u32);

    /// Memory chunk `chunk` no longer holds a block: it was evicted, as a
    /// victim of this policy or because its object changed.
    fn on_memory_leave(&mut self, chunk: u32);

    /// Name up to `out.len()` memory chunks to evict, into `out` from its
    /// start; how many were named. The store evicts those that hold a
    /// block and tells of each with [`Placement::on_memory_leave`].
    fn memory_victims(&mut self, out: &mut [MemoryVictim]) -> usize;

    /// Name up to `out.len()` memory chunks whose blocks a planned stop
    /// writes to disk next, the most worth having back first, into `out`
    /// from its start; how many were named. Each chunk is named once: a
    /// stop that is cut short has written those named first. None named
    /// says there is no more to save.
    fn memory_to_save(&mut self, out: &mut [u32]) -> usize;

    /// The block in disk chunk `chunk` was read, and its bytes checked.
    /// Whether it moves to the memory tier: into the chunk it was read
    /// into, its disk chunk free again.
    fn on_disk_hit(&mut self, chunk: u32) -> bool;

    /// Disk chunk `chunk` took a block: a memory victim's.
    fn on_disk_admit(&mut self, chunk: u32);

    /// Disk chunk `chunk` no longer holds a block: it was evicted, moved
    /// to memory, could not be read back, or its object changed.
    fn on_disk_leave(&mut self, chunk: u32);

    /// Name up to `out.len()` disk chunks to evict, into `out` from its
    /// start; how many were named. The store drops the blocks of those
    /// that hold one and tells of each with [`Placement::on_disk_leave`].
    fn disk_victims(&mut self, out: &mut [u32]) -> usize;
}
