// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a machine's dispatch reads of its graph at run time (contract S1,
//! S2): each state's parent, level, initial target and history, by the
//! state's number, as constant tables a few bytes a state; and the
//! arithmetic of a transition's exits and entries.

use crate::graph::{Graph, Kind, Memory, NO_ROW};

/// No state.
pub const NO_STATE: u8 = u8::MAX;

/// A machine's states, by their number: `S` of them.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Tables<const S: usize> {
    /// Each state's parent, or [`NO_STATE`].
    pub parent: [u8; S],
    /// How deep each state lies, a top state at 0.
    pub level: [u8; S],
    /// The target of each state's initial transition, or [`NO_STATE`].
    pub initial: [u8; S],
    /// What each state's history remembers.
    pub memory: [Memory; S],
    /// The default of each state's history, or [`NO_STATE`].
    pub default: [u8; S],
    /// Each state's row in the graph.
    pub row: [u16; S],
    /// The row of each state's initial transition, or [`NO_ROW`].
    pub initial_row: [u16; S],
    /// The row of each state's history, or [`NO_ROW`].
    pub history_row: [u16; S],
    /// The target of the machine's initial transition.
    pub top: u8,
}

impl<const N: usize> Graph<N> {
    /// How many states the graph has.
    #[must_use]
    pub const fn states(&self) -> usize {
        let rows = self.rows();
        let mut count = 0;
        let mut i = 0;
        while i < rows.len() {
            if matches!(rows[i].kind, Kind::State) {
                count += 1;
            }
            i += 1;
        }
        count
    }

    /// The tables of a checked graph of `S` states.
    #[must_use]
    pub const fn tables<const S: usize>(&self) -> Tables<S> {
        let rows = self.rows();
        let mut t = Tables {
            parent: [NO_STATE; S],
            level: [0; S],
            initial: [NO_STATE; S],
            memory: [Memory::None; S],
            default: [NO_STATE; S],
            row: [NO_ROW; S],
            initial_row: [NO_ROW; S],
            history_row: [NO_ROW; S],
            top: NO_STATE,
        };
        let mut i = 0;
        while i < rows.len() {
            let row = &rows[i];
            let s = row.ordinal as usize;
            let to = if row.to == NO_ROW {
                NO_STATE
            } else {
                rows[row.to as usize].ordinal
            };
            match row.kind {
                Kind::State if s < S => {
                    t.row[s] = i as u16;
                    t.level[s] = row.level;
                    if row.up != NO_ROW {
                        t.parent[s] = rows[row.up as usize].ordinal;
                    }
                }
                Kind::Initial if row.owner == NO_ROW => t.top = to,
                Kind::Initial if s < S => {
                    t.initial[s] = to;
                    t.initial_row[s] = i as u16;
                }
                Kind::History if s < S => {
                    t.memory[s] = row.memory;
                    t.default[s] = to;
                    t.history_row[s] = i as u16;
                }
                Kind::State
                | Kind::Entry
                | Kind::Exit
                | Kind::Initial
                | Kind::History
                | Kind::Transition
                | Kind::Choice
                | Kind::Branch => {}
            }
            i += 1;
        }
        t
    }
}

impl<const S: usize> Tables<S> {
    /// Whether state `below` is state `above` or lies under it.
    #[must_use]
    pub const fn within(&self, below: u8, above: u8) -> bool {
        let mut at = below;
        while at != NO_STATE {
            if at == above {
                return true;
            }
            at = self.parent[at as usize];
        }
        false
    }

    /// Where the exits of a transition from `source` to `target` stop: the
    /// states from the current leaf up to, not including, this one are
    /// exited, and the states from below it down to the target entered.
    /// A transition to its own source exits and enters it; one to a state
    /// above the source exits up to that state and enters nothing; one to
    /// a state below it does not exit the source.
    #[must_use]
    pub const fn pivot(&self, source: u8, target: u8) -> u8 {
        if source == target {
            return self.parent[source as usize];
        }
        let mut at = source;
        while at != NO_STATE {
            if self.within(target, at) {
                return at;
            }
            at = self.parent[at as usize];
        }
        NO_STATE
    }

    /// The states from below `above` down to `target`, outermost first,
    /// and how many: the states a transition enters.
    #[must_use]
    pub const fn path(&self, above: u8, target: u8) -> ([u8; 16], usize) {
        let mut down = [NO_STATE; 16];
        let mut n = 0;
        let mut at = target;
        while at != above && at != NO_STATE && n < down.len() {
            down[n] = at;
            n += 1;
            at = self.parent[at as usize];
        }
        // Outermost first.
        let mut i = 0;
        while i < n / 2 {
            down.swap(i, n - 1 - i);
            i += 1;
        }
        (down, n)
    }
}
