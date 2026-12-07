// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The machine of the contract's example (S5): a log that is closed, or
//! open and then scanning or writing. Its drawing is the first snapshot.

use longshore_statechart::{signals, statechart, Event};

signals! {
    /// The log's signals.
    pub enum Sig { OPEN, FAIL, ENTRY_READ, SYNCED, CLOSE }
}

/// A signal, and whether the entry read holds its chain.
#[derive(Clone, Copy, Debug)]
pub struct Ev(pub Sig, pub bool);

impl Event for Ev {
    type Signal = Sig;
    fn signal(&self) -> Sig {
        self.0
    }
}

/// The log's context: what it counted.
#[derive(Debug, Default)]
pub struct Core {
    /// Times opened.
    pub opened: u32,
    /// Entries taken.
    pub entries: u32,
    /// Times `flushed` was raised.
    pub flushed: u32,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "a machine hands its guards and actions the event by reference"
)]
impl Core {
    pub fn read_record(&mut self, _ev: &Ev) {}
    pub fn count_open(&mut self) {
        self.opened += 1;
    }
    pub fn chain_holds(&self, ev: &Ev) -> bool {
        ev.1
    }
    pub fn take_entry(&mut self, _ev: &Ev) {
        self.entries += 1;
    }
    pub fn raise_flushed(&mut self, _ev: &Ev) {
        self.flushed += 1;
    }
}

statechart! {
    machine Log, context Core, event Ev, signal Sig;
    initial -> closed;
    state closed {
        OPEN -> scanning / read_record;
    }
    state open {
        entry / count_open;
        initial -> writing;
        FAIL -> closed;
    }
    state scanning : open {
        ENTRY_READ {
            [chain_holds] / take_entry;
            [else] -> writing;
        }
    }
    state writing : open {
        SYNCED / raise_flushed;
        CLOSE -> closed;
    }
}
