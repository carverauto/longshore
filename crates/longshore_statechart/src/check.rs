// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The checks of a declaration that need its whole graph (contract S3),
//! run when the crate that declares it is compiled: `checked` resolves
//! every name to a row and stops the build, naming the state, where a
//! rule is broken.

use crate::graph::{same, Graph, Kind, Outcome, Row, NO_ROW};

/// The most states of a machine, and the deepest a state may lie.
pub const STATES_MOST: usize = 255;
/// The deepest a state may lie below a top state.
pub const LEVELS_MOST: u8 = 15;

const WORDS: [&str; 8] = [
    "entry", "exit", "initial", "history", "shallow", "deep", "else", "pass",
];

/// Stop the build with a message made of `parts`.
#[expect(
    clippy::panic,
    reason = "a rule of the notation is broken: the panic is the compile error, in a const context"
)]
pub(crate) const fn fail(parts: [&str; 5]) -> ! {
    let mut text = [0u8; 200];
    let mut n = 0;
    let mut p = 0;
    while p < parts.len() {
        let bytes = parts[p].as_bytes();
        let mut i = 0;
        while i < bytes.len() && n < text.len() {
            text[n] = bytes[i];
            n += 1;
            i += 1;
        }
        p += 1;
    }
    let (head, _) = text.split_at(n);
    // A cut inside a character keeps what stands before it.
    let valid = match core::str::from_utf8(head) {
        Ok(_) => n,
        Err(e) => e.valid_up_to(),
    };
    let (head, _) = head.split_at(valid);
    match core::str::from_utf8(head) {
        Ok(message) => panic!("{}", message),
        Err(_) => panic!("statechart: a rule is broken"),
    }
}

/// Refuse a name that is one of the notation's words.
pub(crate) const fn not_a_word(name: &str, guard: bool) {
    let mut w = 0;
    while w < WORDS.len() {
        // `else` is the name of a choice's last branch.
        let own = guard && same(name, "else");
        if same(name, WORDS[w]) && !own {
            fail(["`", name, "` is one of the notation's words", "", ""]);
        }
        w += 1;
    }
}

/// Whether the state at row `below` is the state at row `above` or lies
/// under it.
pub(crate) const fn within(rows: &[Row], below: u16, above: u16) -> bool {
    let mut at = below;
    while at != NO_ROW {
        if at == above {
            return true;
        }
        at = rows[at as usize].up;
    }
    false
}

/// The order a state's own items stand in: entry, exit, initial, history,
/// then its transitions.
pub(crate) const fn rank(kind: Kind) -> u8 {
    match kind {
        Kind::State => 0,
        Kind::Entry => 1,
        Kind::Exit => 2,
        Kind::Initial => 3,
        Kind::History => 4,
        Kind::Transition | Kind::Choice | Kind::Branch => 5,
    }
}

impl<const N: usize> Graph<N> {
    /// The graph with every name resolved to a row, if the declaration
    /// keeps the notation's rules; the build stops otherwise.
    #[must_use]
    pub const fn checked(self) -> Self {
        if N > NO_ROW as usize {
            fail(["a machine has at most 65,535 rows", "", "", "", ""]);
        }
        if self.len != N {
            fail(["the rows counted and the rows built differ", "", "", "", ""]);
        }
        let named = self.states_placed().targets_found();
        let mut i = 0;
        while i < N {
            if matches!(named.rows[i].kind, Kind::State) {
                named.state_keeps_rules(i);
            }
            i += 1;
        }
        named.all_reached();
        named
    }

    /// Every state given its parent's row, its number and its level, and
    /// every other row its state's; a state stands after its parent, and
    /// its substates before any state that is not below it.
    const fn states_placed(mut self) -> Self {
        let mut owner = NO_ROW;
        let mut states = 0usize;
        let mut i = 0;
        while i < N {
            let row = self.rows[i];
            not_a_word(
                row.name,
                matches!(row.kind, Kind::Branch | Kind::Choice) && row.depth > 0,
            );
            not_a_word(row.action, false);
            if row.depth > LEVELS_MOST && owner != NO_ROW {
                fail([
                    "state `",
                    self.rows[owner as usize].name,
                    "` has a choice nested more than 15 deep",
                    "",
                    "",
                ]);
            }
            if matches!(row.kind, Kind::State) {
                if states == STATES_MOST {
                    fail(["a machine has at most 255 states", "", "", "", ""]);
                }
                let up = self.parent_of(i);
                self.rows[i].up = up;
                self.rows[i].level = if up == NO_ROW {
                    0
                } else {
                    self.rows[up as usize].level + 1
                };
                if self.rows[i].level > LEVELS_MOST {
                    fail([
                        "state `",
                        row.name,
                        "` lies more than 15 levels deep",
                        "",
                        "",
                    ]);
                }
                self.rows[i].ordinal = states as u8;
                owner = i as u16;
                states += 1;
            }
            if owner == NO_ROW && !matches!(row.kind, Kind::Initial) {
                fail([
                    "only the machine's initial transition may stand before its first state",
                    "",
                    "",
                    "",
                    "",
                ]);
            }
            self.rows[i].owner = owner;
            if owner != NO_ROW {
                self.rows[i].ordinal = self.rows[owner as usize].ordinal;
            }
            i += 1;
        }
        self
    }

    /// The row of the parent of the state at row `i`: declared before it,
    /// with nothing between them that is not below that parent.
    const fn parent_of(&self, i: usize) -> u16 {
        let row = &self.rows[i];
        if row.parent.is_empty() {
            return NO_ROW;
        }
        let mut up = NO_ROW;
        let mut j = 0;
        while j < i {
            if matches!(self.rows[j].kind, Kind::State) && same(self.rows[j].name, row.parent) {
                up = j as u16;
            }
            j += 1;
        }
        if up == NO_ROW {
            let declared = self.state_row(row.parent) != NO_ROW;
            fail([
                "state `",
                row.name,
                if declared {
                    "` is declared before its parent `"
                } else {
                    "` has a parent that is no state: `"
                },
                row.parent,
                "`",
            ]);
        }
        j = up as usize + 1;
        while j < i {
            if matches!(self.rows[j].kind, Kind::State) && !within(&self.rows, j as u16, up) {
                let between = self.rows[j].name;
                fail([
                    "state `",
                    row.name,
                    "` is declared after `",
                    between,
                    "`, which is not below its parent",
                ]);
            }
            j += 1;
        }
        up
    }

    /// Every target given its state's row.
    const fn targets_found(mut self) -> Self {
        let mut i = 0;
        while i < N {
            let target = self.rows[i].target;
            if !target.is_empty() {
                let to = self.state_row(target);
                if to == NO_ROW {
                    fail(["there is no state `", target, "`", "", ""]);
                }
                self.rows[i].to = to;
            } else if matches!(self.rows[i].outcome, Outcome::Target | Outcome::History) {
                let owner = self.rows[i].owner;
                if owner == NO_ROW {
                    fail([
                        "the machine's initial transition leads to no state",
                        "",
                        "",
                        "",
                        "",
                    ]);
                }
                fail([
                    "state `",
                    self.rows[owner as usize].name,
                    "` has a row that names no state to lead to",
                    "",
                    "",
                ]);
            }
            i += 1;
        }
        self
    }
}
