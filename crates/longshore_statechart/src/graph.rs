// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A machine as data (contract S2): its rows in model order, built by one
//! call a row in a `const` block, and read by the dispatch for a row's
//! index, by the drawing, and by coverage.

/// What a row is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    /// A state.
    State,
    /// A state's entry action.
    Entry,
    /// A state's exit action.
    Exit,
    /// The machine's initial transition, or a state's.
    Initial,
    /// A state's history, with its default.
    History,
    /// A signal's outcome in a state: a transition, internal or not, or
    /// the event left to the parent.
    Transition,
    /// A choice: a signal, or a guard, whose outcome is the branches
    /// below it.
    Choice,
    /// A branch of a choice with an outcome of its own.
    Branch,
}

/// What a transition, a choice or a branch leads to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Outcome {
    /// Nothing: the row is a state, an entry or an exit.
    None,
    /// A target state.
    Target,
    /// A target state, entered through its history.
    History,
    /// No state changes: an internal transition.
    Internal,
    /// The event is left to the parent.
    Pass,
    /// The branches below.
    Choice,
}

/// What a state's history remembers.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Memory {
    /// The state declares no history.
    None,
    /// The direct substate last entered.
    Shallow,
    /// The leaf last entered.
    Deep,
}

/// No row, and no state.
pub const NO_ROW: u16 = u16::MAX;

/// One row of a machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[non_exhaustive]
pub struct Row {
    /// What the row is.
    pub kind: Kind,
    /// A state's name; a transition's or a choice's first trigger; a
    /// branch's guard, `else` for the last.
    pub name: &'static str,
    /// The triggers of a transition or of a choice on a signal.
    pub triggers: &'static [&'static str],
    /// What it leads to.
    pub outcome: Outcome,
    /// The target state's name, or empty.
    pub target: &'static str,
    /// A state's parent's name, or empty.
    pub parent: &'static str,
    /// The action's name, or empty.
    pub action: &'static str,
    /// 0 for a state's own items; a branch's nesting, from 1.
    pub depth: u8,
    /// A history row's kind.
    pub memory: Memory,
    /// The row of the state the row belongs to; [`NO_ROW`] for the
    /// machine's initial transition. A state's own row for a state.
    pub owner: u16,
    /// The row of the target state, or [`NO_ROW`].
    pub to: u16,
    /// For a state: its parent's row, or [`NO_ROW`].
    pub up: u16,
    /// For a state: its number among the states, in order; for any other
    /// row, its owner's.
    pub ordinal: u8,
    /// For a state: how deep it lies, a top state at 0.
    pub level: u8,
}

impl Row {
    /// Whether the row has a counter (contract S4): a state, an initial
    /// transition, a history, and every outcome that ends an event or
    /// leaves it to the parent. An entry, an exit and a choice have none.
    #[must_use]
    pub const fn counted(&self) -> bool {
        match self.kind {
            Kind::State | Kind::Initial | Kind::History | Kind::Transition | Kind::Branch => true,
            Kind::Entry | Kind::Exit | Kind::Choice => false,
        }
    }

    const EMPTY: Row = Row {
        kind: Kind::State,
        name: "",
        triggers: &[],
        outcome: Outcome::None,
        target: "",
        parent: "",
        action: "",
        depth: 0,
        memory: Memory::None,
        owner: NO_ROW,
        to: NO_ROW,
        up: NO_ROW,
        ordinal: 0,
        level: 0,
    };
}

/// Whether two names are one.
pub(crate) const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// A machine's rows, in model order: `N` of them.
#[derive(Clone, Copy, Debug)]
pub struct Graph<const N: usize> {
    pub(crate) rows: [Row; N],
    pub(crate) len: usize,
}

impl<const N: usize> Default for Graph<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Graph<N> {
    /// A graph with no row yet.
    #[must_use]
    pub const fn new() -> Self {
        Graph {
            rows: [Row::EMPTY; N],
            len: 0,
        }
    }

    const fn push(mut self, row: Row) -> Self {
        if self.len < N {
            self.rows[self.len] = row;
        }
        self.len += 1;
        self
    }

    /// The machine's initial transition: the first row.
    #[must_use]
    pub const fn top(self, target: &'static str, action: &'static str) -> Self {
        self.push(Row {
            kind: Kind::Initial,
            outcome: Outcome::Target,
            target,
            action,
            ..Row::EMPTY
        })
    }

    /// A state, with its parent's name or none.
    #[must_use]
    pub const fn place(self, name: &'static str, parent: &'static str) -> Self {
        self.push(Row {
            kind: Kind::State,
            name,
            parent,
            ..Row::EMPTY
        })
    }

    /// The entry or exit action of the state declared last.
    #[must_use]
    pub const fn edge(self, kind: Kind, action: &'static str) -> Self {
        self.push(Row {
            kind,
            action,
            ..Row::EMPTY
        })
    }

    /// The initial transition of the state declared last.
    #[must_use]
    pub const fn begin(self, target: &'static str, action: &'static str) -> Self {
        self.push(Row {
            kind: Kind::Initial,
            outcome: Outcome::Target,
            target,
            action,
            ..Row::EMPTY
        })
    }

    /// The history of the state declared last, with its default.
    #[must_use]
    pub const fn recall(self, memory: Memory, target: &'static str) -> Self {
        self.push(Row {
            kind: Kind::History,
            outcome: Outcome::Target,
            memory,
            target,
            ..Row::EMPTY
        })
    }

    /// What the state declared last does on `triggers`: an outcome of its
    /// own, or, with [`Outcome::Choice`], the branches that follow.
    #[must_use]
    pub const fn on(
        self,
        triggers: &'static [&'static str],
        outcome: Outcome,
        target: &'static str,
        action: &'static str,
    ) -> Self {
        let kind = match outcome {
            Outcome::Choice => Kind::Choice,
            Outcome::None
            | Outcome::Target
            | Outcome::History
            | Outcome::Internal
            | Outcome::Pass => Kind::Transition,
        };
        let name = if triggers.is_empty() { "" } else { triggers[0] };
        self.push(Row {
            kind,
            name,
            triggers,
            outcome,
            target,
            action,
            ..Row::EMPTY
        })
    }

    /// A branch at nesting `depth` of the choice above it: its guard,
    /// `else` for the last, and its outcome.
    #[must_use]
    pub const fn branch(
        self,
        guard: &'static str,
        outcome: Outcome,
        target: &'static str,
        action: &'static str,
        depth: u8,
    ) -> Self {
        let kind = match outcome {
            Outcome::Choice => Kind::Choice,
            Outcome::None
            | Outcome::Target
            | Outcome::History
            | Outcome::Internal
            | Outcome::Pass => Kind::Branch,
        };
        self.push(Row {
            kind,
            name: guard,
            outcome,
            target,
            action,
            depth,
            ..Row::EMPTY
        })
    }

    /// The rows.
    #[must_use]
    pub const fn rows(&self) -> &[Row] {
        let (rows, _) = self.rows.split_at(if self.len < N { self.len } else { N });
        rows
    }
}
