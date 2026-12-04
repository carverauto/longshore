// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Rows found by name (contract S2): a state's, its initial transition's,
//! its history's, and what it does on a signal along a path of guards.
//! A name the machine does not have stops the build where the lookup is
//! in a `const` context, and panics elsewhere, since a test that names a
//! row that is not there tests nothing.

use crate::check::fail;
use crate::graph::{same, Graph, Kind, NO_ROW};
use crate::Tran;
use core::fmt;

impl<const N: usize> Graph<N> {
    /// What the state named `state` does on `trigger`, any trigger of
    /// the row, through the guards of `path`, `else` among them: the
    /// identity a dispatch that ends there returns.
    ///
    /// # Panics
    /// If the machine has no such row.
    #[must_use]
    pub const fn find(&self, state: &str, trigger: &str, path: &[&str]) -> Tran {
        let row = self.find_row(state, trigger, path);
        if row == NO_ROW {
            fail(["state `", state, "` has no such row for `", trigger, "`"]);
        }
        Tran::at(row)
    }

    /// As [`Graph::find`], or none.
    #[must_use]
    pub const fn seek(&self, state: &str, trigger: &str, path: &[&str]) -> Option<Tran> {
        let row = self.find_row(state, trigger, path);
        if row == NO_ROW {
            None
        } else {
            Some(Tran::at(row))
        }
    }

    /// The row of the state named `name`: what counts its entries.
    ///
    /// # Panics
    /// If the machine has no such state.
    #[must_use]
    pub const fn state(&self, name: &str) -> Tran {
        self.named(self.state_row(name), "no state `", name)
    }

    /// The row of the initial transition of the state named `state`, the
    /// machine's own for an empty name.
    ///
    /// # Panics
    /// If the state has none.
    #[must_use]
    pub const fn initial(&self, state: &str) -> Tran {
        self.named(self.initial_row(state), "no initial transition in `", state)
    }

    /// The row of the history of the state named `state`.
    ///
    /// # Panics
    /// If the state has none.
    #[must_use]
    pub const fn history(&self, state: &str) -> Tran {
        self.named(self.history_row(state), "no history in `", state)
    }

    const fn named(&self, row: u16, what: &str, name: &str) -> Tran {
        if row == NO_ROW {
            fail([what, name, "`", "", ""]);
        }
        Tran::at(row)
    }

    /// The row `tran` names, as text: `state.SIGNAL[guard][else]`.
    #[must_use]
    pub const fn label(&self, tran: Tran) -> Label<'_, N> {
        Label { graph: self, tran }
    }

    /// The row of the state named `name`, or [`NO_ROW`].
    pub(crate) const fn state_row(&self, name: &str) -> u16 {
        let rows = self.rows();
        let mut i = 0;
        while i < rows.len() {
            if matches!(rows[i].kind, Kind::State) && same(rows[i].name, name) {
                return i as u16;
            }
            i += 1;
        }
        NO_ROW
    }

    /// The row of the initial transition of the state named `state`, the
    /// machine's own for an empty name; or [`NO_ROW`].
    pub(crate) const fn initial_row(&self, state: &str) -> u16 {
        if state.is_empty() {
            return 0;
        }
        self.item_row(state, Kind::Initial)
    }

    /// The row of the history of the state named `state`, or [`NO_ROW`].
    pub(crate) const fn history_row(&self, state: &str) -> u16 {
        self.item_row(state, Kind::History)
    }

    const fn item_row(&self, state: &str, kind: Kind) -> u16 {
        let rows = self.rows();
        let at = self.state_row(state);
        if at == NO_ROW {
            return NO_ROW;
        }
        let mut i = at as usize + 1;
        while i < rows.len() && !matches!(rows[i].kind, Kind::State) {
            if rows[i].kind as u8 == kind as u8 {
                return i as u16;
            }
            i += 1;
        }
        NO_ROW
    }

    /// The row of what the state named `state` does on `trigger`, through
    /// the guards of `path`; or [`NO_ROW`].
    pub(crate) const fn find_row(&self, state: &str, trigger: &str, path: &[&str]) -> u16 {
        let rows = self.rows();
        let at = self.state_row(state);
        if at == NO_ROW {
            return NO_ROW;
        }
        let mut i = at as usize + 1;
        while i < rows.len() && !matches!(rows[i].kind, Kind::State) {
            let r = &rows[i];
            if r.depth == 0 && has(r.triggers, trigger) {
                return self.follow(i, path);
            }
            i += 1;
        }
        NO_ROW
    }

    /// From the choice at row `from`, the row `path` leads to.
    const fn follow(&self, from: usize, path: &[&str]) -> u16 {
        let rows = self.rows();
        let mut at = from;
        let mut d = 0;
        while d < path.len() {
            let mut j = at + 1;
            let mut found = false;
            while j < rows.len() {
                let b = &rows[j];
                let branch = matches!(b.kind, Kind::Branch | Kind::Choice) && b.depth as usize > d;
                if !branch {
                    break;
                }
                if b.depth as usize == d + 1 && same(b.name, path[d]) {
                    at = j;
                    found = true;
                    break;
                }
                j += 1;
            }
            if !found {
                return NO_ROW;
            }
            d += 1;
        }
        at as u16
    }
}

/// A row's name as text: `state`, `state.initial`, `state.history`,
/// `state.entry`, `state.exit`, or `state.SIGNAL[guard][else]`.
#[derive(Clone, Copy, Debug)]
pub struct Label<'a, const N: usize> {
    graph: &'a Graph<N>,
    tran: Tran,
}

impl<const N: usize> fmt::Display for Label<'_, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let rows = self.graph.rows();
        let at = self.tran.row() as usize;
        let Some(row) = rows.get(at) else {
            return f.write_str("?");
        };
        let owner = rows.get(row.owner as usize).map_or("", |r| r.name);
        match row.kind {
            Kind::State => f.write_str(row.name),
            Kind::Initial if at == 0 => f.write_str("initial"),
            Kind::Initial => write!(f, "{owner}.initial"),
            Kind::History => write!(f, "{owner}.history"),
            Kind::Entry => write!(f, "{owner}.entry"),
            Kind::Exit => write!(f, "{owner}.exit"),
            Kind::Transition | Kind::Choice | Kind::Branch => {
                // The rows of the path: the trigger's, then each guard's.
                let mut path = [at; 16];
                let mut n = 1;
                let mut depth = row.depth;
                let mut i = at;
                while depth > 0 && i > 0 && n < path.len() {
                    i -= 1;
                    if rows[i].depth < depth {
                        depth = rows[i].depth;
                        path[n] = i;
                        n += 1;
                    }
                }
                write!(f, "{owner}.{}", rows[path[n - 1]].name)?;
                for &guard in path[..n - 1].iter().rev() {
                    write!(f, "[{}]", rows[guard].name)?;
                }
                Ok(())
            }
        }
    }
}

/// Whether `trigger` is one of `triggers`.
const fn has(triggers: &[&str], trigger: &str) -> bool {
    let mut i = 0;
    while i < triggers.len() {
        if same(triggers[i], trigger) {
            return true;
        }
        i += 1;
    }
    false
}
