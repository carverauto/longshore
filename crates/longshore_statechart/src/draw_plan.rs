// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The drawing's plan (contract S5, steps 1 to 5): the rows that are
//! shown, each with its depth and its label; the transitions grouped into
//! nets by the row they lead to; and each net's lane. Nothing is searched
//! for: every step is one pass over the rows or over the nets.

use crate::draw::View;
use crate::graph::{Kind, Memory, Outcome, Row, NO_ROW};

/// What stands to the right of a row's label.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Right {
    /// Nothing.
    Nothing,
    /// A state's rail.
    Rail,
    /// An internal transition's stub.
    Stub,
    /// A line to the lane of the net of this index.
    Net(usize),
}

/// A row that is shown.
#[derive(Clone, Debug)]
pub(crate) struct Line {
    /// Its row in the graph.
    pub(crate) row: usize,
    /// A depth is two columns.
    pub(crate) depth: usize,
    /// Its label.
    pub(crate) label: String,
    /// What stands to its right.
    pub(crate) right: Right,
}

impl Line {
    /// The columns of its indentation and its label.
    pub(crate) fn text(&self) -> usize {
        2 * self.depth + self.label.chars().count()
    }

    /// The columns it is measured as: three more for an internal
    /// transition's stub; one more where a line starts, so that the line
    /// does not touch the label of the widest row; and two more for a
    /// state, so that its rail shows before the first lane.
    pub(crate) fn measure(&self) -> usize {
        self.text()
            + match self.right {
                Right::Stub => 3,
                Right::Rail => 2,
                Right::Net(_) => 1,
                Right::Nothing => 0,
            }
    }
}

/// The transitions that lead to one row, and the lane they share.
#[derive(Clone, Debug)]
pub(crate) struct Net {
    /// The line of the state they lead to.
    pub(crate) rail: usize,
    /// Whether they enter it through its history.
    pub(crate) history: bool,
    /// The lines they start from, in order.
    pub(crate) sources: Vec<usize>,
    /// Its lane, the innermost 0.
    pub(crate) lane: usize,
}

impl Net {
    /// The first and the last line it spans.
    pub(crate) fn range(&self) -> (usize, usize) {
        let first = self.sources.first().copied().unwrap_or(self.rail);
        let last = self.sources.last().copied().unwrap_or(self.rail);
        (first.min(self.rail), last.max(self.rail))
    }
}

/// A method's name as its brief: spaces for underscores.
fn brief(name: &str) -> String {
    name.replace('_', " ")
}

/// Where the contents of the state at row `s` end: at the next state
/// that is not below it.
fn end_of(rows: &[Row], s: usize) -> usize {
    let level = rows[s].level;
    (s + 1..rows.len())
        .find(|&j| rows[j].kind == Kind::State && rows[j].level <= level)
        .unwrap_or(rows.len())
}

/// A row's depth: a state's level; a state's items one deeper than the
/// state, and a choice's branches one deeper than the choice.
fn depth_of(rows: &[Row], row: &Row) -> usize {
    match (row.kind, rows.get(row.owner as usize)) {
        (Kind::State, _) => usize::from(row.level),
        (_, Some(owner)) if row.owner != NO_ROW => {
            usize::from(owner.level) + 1 + usize::from(row.depth)
        }
        _ => 0,
    }
}

/// A row's label, with ` / brief` for its action if `view` shows briefs.
fn label_of(row: &Row, view: &View<'_>, folded: bool) -> String {
    let mut label = match row.kind {
        Kind::State => String::from(row.name),
        Kind::Entry => String::from("entry"),
        Kind::Exit => String::from("exit"),
        Kind::Initial => String::from("●"),
        Kind::History if row.memory == Memory::Deep => String::from("H*"),
        Kind::History => String::from("H"),
        Kind::Transition | Kind::Choice if row.depth == 0 => row.triggers.join(", "),
        Kind::Transition | Kind::Choice | Kind::Branch if row.name == "else" => {
            String::from("[else]")
        }
        Kind::Transition | Kind::Choice | Kind::Branch => format!("[{}]", brief(row.name)),
    };
    if folded {
        label.push_str(" …");
    }
    if view.briefs && !row.action.is_empty() {
        label.push_str(" / ");
        label.push_str(&brief(row.action));
    }
    if row.outcome == Outcome::Pass {
        label.push_str(" ↑");
    }
    label
}

/// Step 1 and 2: the rows that are shown, in model order, the contents
/// of folded states skipped; `shown[row]` is the row's line, if it has
/// one. A net is not yet known: a row that leads somewhere has
/// [`Right::Nothing`] until [`nets`].
pub(crate) fn lines(rows: &[Row], view: &View<'_>) -> (Vec<Line>, Vec<Option<usize>>) {
    let mut lines = Vec::new();
    let mut shown = vec![None; rows.len()];
    let mut hidden_to = 0;
    for (i, row) in rows.iter().enumerate() {
        if i < hidden_to {
            continue;
        }
        // A folded state is marked so whether or not it hides a row.
        let folded = row.kind == Kind::State && view.folds(row);
        if folded {
            hidden_to = end_of(rows, i);
        }
        let right = match (row.kind, row.outcome) {
            (Kind::State, _) => Right::Rail,
            (_, Outcome::Internal) => Right::Stub,
            _ => Right::Nothing,
        };
        shown[i] = Some(lines.len());
        lines.push(Line {
            row: i,
            depth: depth_of(rows, row),
            label: label_of(row, view, folded),
            right,
        });
    }
    (lines, shown)
}

/// Step 4 and 5, the first half: each transition's target line, its
/// target's or that of the outermost folded state that hides it, and the
/// transitions grouped into nets by target line, those into a history a
/// net of their own unless the target is hidden.
pub(crate) fn nets(rows: &[Row], lines: &mut [Line], shown: &[Option<usize>]) -> Vec<Net> {
    let mut nets: Vec<Net> = Vec::new();
    for (at, line) in lines.iter_mut().enumerate() {
        let row = &rows[line.row];
        let leads = matches!(row.outcome, Outcome::Target | Outcome::History);
        if !leads || row.to == NO_ROW {
            continue;
        }
        // The nearest state at or above the target that has a line is
        // the target, or the outermost folded state that hides it.
        let mut state = row.to;
        while state != NO_ROW && shown.get(state as usize).is_some_and(Option::is_none) {
            state = rows[state as usize].up;
        }
        let Some(rail) = shown.get(state as usize).copied().flatten() else {
            continue;
        };
        let history = row.outcome == Outcome::History && state == row.to;
        let known = nets
            .iter()
            .position(|n| n.rail == rail && n.history == history);
        let index = known.unwrap_or(nets.len());
        if known.is_none() {
            nets.push(Net {
                rail,
                history,
                sources: Vec::new(),
                lane: 0,
            });
        }
        nets[index].sources.push(at);
        line.right = Right::Net(index);
    }
    nets
}

/// Step 5, the second half: the nets assigned to lanes, the shortest
/// range first, nets of one length in the order of their first lines,
/// each into the innermost lane free over its whole range. The number of
/// lanes.
pub(crate) fn lanes(nets: &mut [Net]) -> usize {
    let mut order: Vec<usize> = (0..nets.len()).collect();
    order.sort_by_key(|&n| {
        let (first, last) = nets[n].range();
        (last - first, first, nets[n].history, nets[n].rail)
    });
    let mut taken: Vec<Vec<(usize, usize)>> = Vec::new();
    for n in order {
        let (first, last) = nets[n].range();
        let free = taken
            .iter()
            .position(|lane| lane.iter().all(|&(a, b)| last < a || first > b));
        let lane = free.unwrap_or(taken.len());
        if free.is_none() {
            taken.push(Vec::new());
        }
        taken[lane].push((first, last));
        nets[n].lane = lane;
    }
    taken.len()
}
