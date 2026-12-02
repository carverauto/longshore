// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A policy of the test's own: it records what a store tells it, and names
//! the victims and gives the answers the test wrote down.

use longshore_s3_cache::store::{Fate, MemoryVictim, Placement};

/// What the store told the policy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Told {
    Hit(u32),
    Admit(u32),
    Leave(u32),
    /// Asked for this many victims.
    Victims(usize),
    DiskHit(u32),
    DiskAdmit(u32),
    DiskLeave(u32),
    /// Asked for this many victims of the disk tier.
    DiskVictims(usize),
}

/// Records what it is told, and names the victims the test wrote down.
#[derive(Default)]
pub struct Scripted {
    pub told: Vec<Told>,
    /// The chunks to name at the next request.
    pub next: Vec<u32>,
    /// Their fate: to disk, unless the test says dropped.
    pub drop: bool,
    /// How many to say were named, if not as many as there are.
    pub claim: Option<usize>,
    /// Whether a block read on disk moves to memory.
    pub promote: bool,
    /// The disk chunks to name at the next request.
    pub disk_next: Vec<u32>,
    /// The memory chunks a planned stop is to save, in this order.
    pub save_next: Vec<u32>,
}

impl Scripted {
    /// What the policy was told since the last look.
    pub fn take(&mut self) -> Vec<Told> {
        std::mem::take(&mut self.told)
    }
}

impl Placement for Scripted {
    fn on_memory_hit(&mut self, chunk: u32) {
        self.told.push(Told::Hit(chunk));
    }

    fn on_memory_admit(&mut self, chunk: u32) {
        self.told.push(Told::Admit(chunk));
    }

    fn on_memory_leave(&mut self, chunk: u32) {
        self.told.push(Told::Leave(chunk));
    }

    fn memory_victims(&mut self, out: &mut [MemoryVictim]) -> usize {
        self.told.push(Told::Victims(out.len()));
        let named = self.next.len().min(out.len());
        let fate = if self.drop { Fate::Drop } else { Fate::Demote };
        for (slot, chunk) in out.iter_mut().zip(&self.next) {
            *slot = MemoryVictim::new(*chunk, fate);
        }
        self.next.clear();
        self.claim.take().unwrap_or(named)
    }

    fn memory_to_save(&mut self, out: &mut [u32]) -> usize {
        let named = self.save_next.len().min(out.len());
        for (slot, chunk) in out.iter_mut().zip(self.save_next.drain(..named)) {
            *slot = chunk;
        }
        named
    }

    fn on_disk_hit(&mut self, chunk: u32) -> bool {
        self.told.push(Told::DiskHit(chunk));
        self.promote
    }

    fn on_disk_admit(&mut self, chunk: u32) {
        self.told.push(Told::DiskAdmit(chunk));
    }

    fn on_disk_leave(&mut self, chunk: u32) {
        self.told.push(Told::DiskLeave(chunk));
    }

    fn disk_victims(&mut self, out: &mut [u32]) -> usize {
        self.told.push(Told::DiskVictims(out.len()));
        let named = self.disk_next.len().min(out.len());
        out[..named].copy_from_slice(&self.disk_next[..named]);
        self.disk_next.clear();
        named
    }
}
