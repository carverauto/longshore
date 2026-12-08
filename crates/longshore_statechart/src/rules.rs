// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The notation's rules that a graph keeps once its names are resolved
//! (contract S0, S3): what a state may hold and in which order, each
//! signal once, a choice's guards and its `[else]`, where an outcome may
//! lead, and every state reached.

use crate::check::{fail, not_a_word, rank, within};
use crate::graph::{same, Graph, Kind, Memory, Outcome, NO_ROW};

impl<const N: usize> Graph<N> {
    /// The rules of one state, at row `s`.
    pub(crate) const fn state_keeps_rules(&self, s: usize) {
        let name = self.rows[s].name;
        let seen = self.items_keep_rules(s);
        let composite = self.has_substates(s);
        if composite && seen[3] == 0 {
            fail([
                "state `",
                name,
                "` has substates and no initial transition",
                "",
                "",
            ]);
        }
        if !composite && (seen[3] > 0 || seen[4] > 0) {
            fail([
                "state `",
                name,
                "` has an initial transition or a history and no substates",
                "",
                "",
            ]);
        }
        let mut i = s + 1;
        while i < N && !matches!(self.rows[i].kind, Kind::State) {
            self.outcome_keeps_rules(s, i);
            i += 1;
        }
    }

    /// The items of the state at row `s`, each kind counted: in their
    /// order, no entry, exit, initial or history twice, and each signal's
    /// rules kept. A machine has at most 65,535 rows, so a count cannot
    /// overflow.
    const fn items_keep_rules(&self, s: usize) -> [u16; 6] {
        let name = self.rows[s].name;
        let mut seen = [0u16; 6];
        let mut last = 0u8;
        let mut i = s + 1;
        while i < N && !matches!(self.rows[i].kind, Kind::State) {
            let row = &self.rows[i];
            let r = rank(row.kind);
            if r < last {
                fail([
                    "the items of state `",
                    name,
                    "` stand out of order: entry, exit, initial, history, then its transitions",
                    "",
                    "",
                ]);
            }
            last = r;
            seen[r as usize] += 1;
            if r < 5 && seen[r as usize] > 1 {
                fail([
                    "state `",
                    name,
                    "` has two entry, exit, initial or history items",
                    "",
                    "",
                ]);
            }
            if row.depth == 0 && r == 5 {
                self.signals_once(s, i);
                if self.only_passes(i) {
                    fail([
                        "state `",
                        name,
                        "` leaves `",
                        row.name,
                        "` to its parent as all it does with it",
                    ]);
                }
                self.choice_keeps_rules(s, i, row.name, false);
            }
            i += 1;
        }
        seen
    }

    /// Whether a state stands directly below the state at row `s`.
    const fn has_substates(&self, s: usize) -> bool {
        let mut i = s + 1;
        while i < N {
            if matches!(self.rows[i].kind, Kind::State) && self.rows[i].up as usize == s {
                return true;
            }
            i += 1;
        }
        false
    }

    /// No trigger of the row at `i` is named again in its state, at `s`:
    /// in the row itself or in a later one.
    const fn signals_once(&self, s: usize, i: usize) {
        let triggers = self.rows[i].triggers;
        let mut a = 0;
        while a < triggers.len() {
            not_a_word(triggers[a], false);
            let mut b = a + 1;
            while b < triggers.len() {
                if same(triggers[a], triggers[b]) {
                    fail([
                        "state `",
                        self.rows[s].name,
                        "` handles `",
                        triggers[a],
                        "` twice",
                    ]);
                }
                b += 1;
            }
            let mut j = i + 1;
            while j < N && !matches!(self.rows[j].kind, Kind::State) {
                let other = &self.rows[j];
                let mut c = 0;
                while other.depth == 0 && c < other.triggers.len() {
                    if same(triggers[a], other.triggers[c]) {
                        fail([
                            "state `",
                            self.rows[s].name,
                            "` handles `",
                            triggers[a],
                            "` twice",
                        ]);
                    }
                    c += 1;
                }
                j += 1;
            }
            a += 1;
        }
    }

    /// Whether every outcome of the row at `head`, a signal's, leaves the
    /// signal to the parent: what leaving the signal out says.
    const fn only_passes(&self, head: usize) -> bool {
        let mut passes = false;
        let mut i = head;
        while i < N && (i == head || self.rows[i].depth > 0) {
            if !matches!(self.rows[i].outcome, Outcome::Pass | Outcome::Choice) {
                return false;
            }
            passes = passes || matches!(self.rows[i].outcome, Outcome::Pass);
            i += 1;
        }
        passes
    }

    /// The rules of the choice whose head is at row `head`, in the state
    /// at `s`, for `signal`: no guard twice among its branches, and no
    /// `pass` after an action, `acted` telling whether one came before
    /// this row.
    const fn choice_keeps_rules(&self, s: usize, head: usize, signal: &str, acted: bool) {
        let state = self.rows[s].name;
        let row = &self.rows[head];
        let acted = acted || !row.action.is_empty();
        if matches!(row.outcome, Outcome::Pass) && acted {
            fail([
                "state `",
                state,
                "` leaves `",
                signal,
                "` to its parent after an action",
            ]);
        }
        if !matches!(row.kind, Kind::Choice) {
            return;
        }
        let depth = row.depth + 1;
        let mut i = head + 1;
        while i < N && self.rows[i].depth >= depth && !matches!(self.rows[i].kind, Kind::State) {
            let branch = &self.rows[i];
            if branch.depth == depth {
                let mut j = i + 1;
                while j < N
                    && self.rows[j].depth >= depth
                    && !matches!(self.rows[j].kind, Kind::State)
                {
                    if self.rows[j].depth == depth && same(self.rows[j].name, branch.name) {
                        fail([
                            "state `",
                            state,
                            "` has guard `",
                            branch.name,
                            "` twice in a choice",
                        ]);
                    }
                    j += 1;
                }
                self.choice_keeps_rules(s, i, signal, acted);
            }
            i += 1;
        }
    }

    /// The rules of the outcome of the row at `i`, in the state at `s`.
    const fn outcome_keeps_rules(&self, s: usize, i: usize) {
        let state = self.rows[s].name;
        let row = &self.rows[i];
        let to = row.to;
        match row.kind {
            Kind::Initial if !within(&self.rows, self.rows[to as usize].up, s as u16) => {
                fail([
                    "the initial transition of `",
                    state,
                    "` does not lead below it",
                    "",
                    "",
                ]);
            }
            Kind::History => {
                let direct = self.rows[to as usize].up as usize == s;
                let below = within(&self.rows, self.rows[to as usize].up, s as u16);
                let holds = match row.memory {
                    Memory::Shallow => direct,
                    Memory::Deep | Memory::None => below,
                };
                if !holds {
                    fail([
                        "the history of `",
                        state,
                        "` has a default that is not a substate of it",
                        "",
                        "",
                    ]);
                }
            }
            Kind::Transition | Kind::Branch if matches!(row.outcome, Outcome::History) => {
                let target = self.rows[to as usize].name;
                if self.history_row(target) == NO_ROW {
                    fail([
                        "state `",
                        state,
                        "` enters the history of `",
                        target,
                        "`, which declares none",
                    ]);
                }
            }
            Kind::State
            | Kind::Entry
            | Kind::Exit
            | Kind::Initial
            | Kind::Transition
            | Kind::Choice
            | Kind::Branch => {}
        }
    }

    /// Every state is reached from the machine's initial transition. A
    /// state is reached once the machine's initial transition, or a
    /// transition of a reached state, leads to it or below it. A state
    /// such a transition comes to rest at runs its initial transition; one
    /// it enters through its history runs the history's default or,
    /// shallow, the initial transition of the substate it remembers, which
    /// was reached. A state entered only on the way to another runs
    /// neither.
    pub(crate) const fn all_reached(&self) {
        let mut shallow = [false; N];
        let mut h = 0;
        while h < N {
            let row = &self.rows[h];
            if matches!(row.kind, Kind::History) && matches!(row.memory, Memory::Shallow) {
                shallow[row.owner as usize] = true;
            }
            h += 1;
        }
        let mut reached = [false; N];
        let mut rests = [false; N];
        let mut recalled = [false; N];
        let mut changed = true;
        while changed {
            changed = false;
            let mut i = 0;
            while i < N {
                let row = &self.rows[i];
                let live = match row.kind {
                    Kind::Initial => row.owner == NO_ROW || rests[row.owner as usize],
                    Kind::History => recalled[row.owner as usize],
                    Kind::Transition | Kind::Branch => reached[row.owner as usize],
                    Kind::State => {
                        let up = row.up as usize;
                        let remembered = row.up != NO_ROW && recalled[up] && shallow[up];
                        if remembered && reached[i] && !rests[i] {
                            rests[i] = true;
                            changed = true;
                        }
                        false
                    }
                    Kind::Entry | Kind::Exit | Kind::Choice => false,
                };
                if live && row.to != NO_ROW {
                    let to = row.to as usize;
                    if matches!(row.outcome, Outcome::History) {
                        changed |= !recalled[to];
                        recalled[to] = true;
                    } else {
                        changed |= !rests[to];
                        rests[to] = true;
                    }
                    changed |= self.enter(&mut reached, row.to);
                }
                i += 1;
            }
        }
        let mut i = 0;
        while i < N {
            if matches!(self.rows[i].kind, Kind::State) && !reached[i] {
                fail(["state `", self.rows[i].name, "` cannot be reached", "", ""]);
            }
            i += 1;
        }
    }

    /// Mark the state at row `at` reached, and the states above it;
    /// whether any was not.
    const fn enter(&self, reached: &mut [bool; N], mut at: u16) -> bool {
        let mut changed = false;
        while at != NO_ROW && !reached[at as usize] {
            reached[at as usize] = true;
            changed = true;
            at = self.rows[at as usize].up;
        }
        changed
    }
}
