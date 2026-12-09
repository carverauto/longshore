// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The machine under test: a primary of a group of three deciding what it
//! commits, in fast mode from the replicas' memory and in guarded mode from
//! their disks (`add-vsr`, V4 and V6). Its structure is `crate::chart`,
//! generated from the Lean chart; this is its data and the code of its
//! guards and actions, which the Lean model judges by replaying its steps.

pub use crate::chart::Sig;
use longshore_statechart::Event;

/// One event: its signal and what it carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ev {
    /// The signal.
    pub sig: Sig,
    /// The backup a `PREPARE_OK` comes from, 0 or 1.
    pub who: u8,
    /// The op a `PREPARE_OK` or `FLUSHED` reports.
    pub op: u64,
    /// The `flushed` a `PREPARE_OK` reports.
    pub flushed: u64,
    /// How many replicas the primary reaches, itself counted, on `PEER_BACK`.
    pub reachable: u8,
}

impl Event for Ev {
    type Signal = Sig;
    fn signal(&self) -> Sig {
        self.sig
    }
}

/// The primary's data: its own positions and one row for each backup.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Core {
    /// The highest op the primary has prepared.
    pub prepared: u64,
    /// The highest op the primary has flushed.
    pub own_flushed: u64,
    /// Each backup's highest op reported prepared.
    pub acked: [u64; 2],
    /// Each backup's highest op reported flushed.
    pub flushed: [u64; 2],
    /// The highest op committed.
    pub committed: u64,
    /// A deliberate bug: guarded mode commits from memory, as fast mode does.
    pub bug: bool,
}

/// The second highest of three values: what two of three replicas hold.
/// Sorted, not the model's formula, so the two are written independently.
fn second_highest(mut v: [u64; 3]) -> u64 {
    v.sort_unstable();
    v[1]
}

impl Core {
    fn in_memory(&self) -> u64 {
        second_highest([self.prepared, self.acked[0], self.acked[1]])
    }

    fn on_disks(&self) -> u64 {
        if self.bug {
            return self.in_memory();
        }
        second_highest([self.own_flushed, self.flushed[0], self.flushed[1]])
    }

    // Guards.
    pub(crate) fn commits_in_memory(&self, _: &Ev) -> bool {
        self.in_memory() > self.committed
    }
    pub(crate) fn commits_on_disks(&self, _: &Ev) -> bool {
        self.on_disks() > self.committed
    }
    pub(crate) fn all_reachable(&self, ev: &Ev) -> bool {
        ev.reachable >= 3
    }

    // Actions.
    pub(crate) fn prepare(&mut self, _: &Ev) {
        self.prepared += 1;
    }
    pub(crate) fn tally(&mut self, ev: &Ev) {
        match ev.sig {
            Sig::PREPARE_OK => {
                let w = usize::from(ev.who);
                if w < 2 {
                    let op = ev.op.min(self.prepared);
                    self.acked[w] = self.acked[w].max(op);
                    self.flushed[w] = self.flushed[w].max(ev.flushed.min(op));
                }
            }
            Sig::FLUSHED => self.own_flushed = self.own_flushed.max(ev.op.min(self.prepared)),
            Sig::SUBMIT | Sig::PEER_MISSED | Sig::PEER_BACK => {}
        }
    }
    pub(crate) fn commit_in_memory(&mut self, _: &Ev) {
        self.committed = self.in_memory();
    }
    pub(crate) fn commit_on_disks(&mut self, _: &Ev) {
        self.committed = self.on_disks();
    }
}
