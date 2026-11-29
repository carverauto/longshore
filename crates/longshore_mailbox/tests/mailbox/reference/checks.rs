// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The mailbox's properties, as the reference sees them.

use super::*;

pub const TAKEN_ONCE: &str = "every message accepted is taken at most once, and none refused is";
pub const ALL_TAKEN: &str = "once closed, every message accepted has been taken";
pub const ONE_STOP: &str = "at most one Stop is delivered, and no message after it";
pub const ONE_HOLDER: &str = "every slot is free or has one holder: none lost, none held twice";
pub const TAG_ONCE: &str = "a detached tag is returned at most once";
pub const PROPERTIES: [&str; 5] = [TAKEN_ONCE, ALL_TAKEN, ONE_STOP, ONE_HOLDER, TAG_ONCE];

/// Cases an exploration must reach.
pub const CASES: [&str; 5] = [
    "a send refused because the queue is full",
    "a call answered",
    "a call ended by the mailbox closing",
    "a detached caller's tag returned",
    "a Stop delivered",
];

impl Reference {
    /// Each of [`PROPERTIES`], whether it holds now.
    pub fn holds(&self) -> [bool; 5] {
        [
            !self.taken_twice && self.taken & !self.accepted == 0 && self.taken & self.refused == 0,
            !self.receiver_closed || self.accepted & !self.taken == 0,
            self.stops <= 1 && !self.after_stop,
            self.one_holder(),
            self.tags <= 1,
        ]
    }

    /// Every slot is free, held by one caller, or waiting for its detached
    /// answer: in exactly one of these places, so none is lost and none is
    /// held twice.
    fn one_holder(&self) -> bool {
        let mut held: Vec<u32> = self.free.clone();
        for s in self.calls {
            if let Stage::Queued(slot, _) | Stage::Sent(slot) = s {
                held.push(slot);
            }
        }
        if let Raw::Held(slot) | Raw::Sent(slot) = self.raw {
            held.push(slot);
        }
        for (slot, cell) in self.cells.iter().enumerate() {
            let caller_gone = cell.detached && cell.sent;
            if caller_gone {
                held.push(slot as u32);
            }
        }
        let mut sorted = held.clone();
        sorted.sort_unstable();
        sorted.dedup();
        sorted.len() == held.len() && held.len() == SLOTS as usize
    }

    /// The names of the properties that do not hold.
    pub fn broken(&self) -> Vec<&'static str> {
        PROPERTIES
            .iter()
            .zip(self.holds())
            .filter(|(_, holds)| !holds)
            .map(|(name, _)| *name)
            .collect()
    }

    /// Whether case `i` of [`CASES`] has been reached.
    pub fn reached(&self, i: usize) -> bool {
        self.last & (1 << i) != 0
    }
}
