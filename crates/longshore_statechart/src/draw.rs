// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The drawing of a machine as text (contract S5, S6), in the Linear
//! Statechart Notation: one row a line, a state's rail to the right of
//! its name, and each transition a line to the lane it shares with every
//! other into the same state. The same rows and view give the same bytes
//! on every host.

use crate::counts::Counts;
use crate::draw_plan::{lanes, lines, nets, Line, Net, Right};
use crate::graph::{Kind, Row};
use std::path::Path;

/// What of a machine a drawing shows.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    folded: &'a [&'a str],
    level: Option<u8>,
    pub(crate) briefs: bool,
    counts: Option<&'a Counts>,
}

impl Default for View<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> View<'a> {
    /// Everything: no state folded, the briefs of actions shown, no
    /// counts.
    #[must_use]
    pub const fn new() -> Self {
        View {
            folded: &[],
            level: None,
            briefs: true,
            counts: None,
        }
    }

    /// With the states named in `states` folded: their rows not shown.
    #[must_use]
    pub const fn fold(mut self, states: &'a [&'a str]) -> Self {
        self.folded = states;
        self
    }

    /// With every state at `level` or deeper folded, the top states
    /// being at level 1: `level(2)` shows the top states' own rows and
    /// their substates folded.
    #[must_use]
    pub const fn level(mut self, level: u8) -> Self {
        self.level = Some(level);
        self
    }

    /// With the briefs of actions shown, or not.
    #[must_use]
    pub const fn briefs(mut self, shown: bool) -> Self {
        self.briefs = shown;
        self
    }

    /// With the count of each row that has a counter, and the unhandled
    /// pairs that were met.
    #[must_use]
    pub const fn counts(mut self, counts: &'a Counts) -> Self {
        self.counts = Some(counts);
        self
    }

    /// Whether the state of `row` is folded.
    pub(crate) fn folds(&self, row: &Row) -> bool {
        self.folded.contains(&row.name) || self.level.is_some_and(|l| row.level + 1 >= l)
    }
}

/// Where everything stands: the lines, the nets, and the columns.
struct Plan {
    lines: Vec<Line>,
    nets: Vec<Net>,
    /// For each state with a guide: its column, and the lines it spans.
    guides: Vec<(usize, usize, usize)>,
    /// The column before the first lane.
    width: usize,
    /// The column of the last lane.
    last: usize,
}

impl Plan {
    /// The column of lane `lane`: the lanes begin one column after the
    /// widest row, two columns a lane.
    const fn column(&self, lane: usize) -> usize {
        self.width + 1 + 2 * lane
    }
}

/// A state that has anything two depths or more below it has a guide,
/// in its own column on every line it contains.
fn guides(rows: &[Row], lines: &[Line]) -> Vec<(usize, usize, usize)> {
    let mut guides = Vec::new();
    for (s, line) in lines.iter().enumerate() {
        if rows[line.row].kind != Kind::State {
            continue;
        }
        let within = |l: &&Line| rows[l.row].kind != Kind::State || l.depth > line.depth;
        let end = s + 1 + lines[s + 1..].iter().take_while(within).count();
        if lines[s + 1..end].iter().any(|l| l.depth >= line.depth + 2) {
            guides.push((2 * line.depth, s + 1, end));
        }
    }
    guides
}

/// The drawing of the machine whose rows are `rows`, as `view` shows it:
/// each line without trailing blanks and ended by a line feed.
#[must_use]
pub fn draw(rows: &[Row], view: &View<'_>) -> String {
    let (mut shown_lines, shown) = lines(rows, view);
    let mut found = nets(rows, &mut shown_lines, &shown);
    let lane_count = lanes(&mut found);
    let width = shown_lines.iter().map(Line::measure).max().unwrap_or(0);
    let plan = Plan {
        guides: guides(rows, &shown_lines),
        lines: shown_lines,
        nets: found,
        width,
        // With no lane, a rail ends where the first lane would stand.
        last: width + 1 + 2 * lane_count.saturating_sub(1),
    };
    let mut text = String::new();
    for at in 0..plan.lines.len() {
        let mut line: String = paint(&plan, at).into_iter().collect();
        let row = plan.lines[at].row;
        match view.counts {
            Some(counts) if rows[row].counted() => {
                let count = counts.rows.get(row).copied().unwrap_or(0);
                let zero = if count == 0 { " !" } else { "" };
                line.push_str(&format!(" {count:>8}{zero}"));
            }
            Some(_) | None => line.truncate(line.trim_end().len()),
        }
        text.push_str(&line);
        text.push('\n');
    }
    for pair in view.counts.iter().flat_map(|c| &c.unhandled) {
        let (leaf, signal, count) = (pair.leaf, pair.signal, pair.count);
        text.push_str(&format!("unhandled  {leaf}  {signal}  {count}\n"));
    }
    text
}

/// Line `at` of the drawing, a character a column, up to the last lane.
fn paint(plan: &Plan, at: usize) -> Vec<char> {
    let line = &plan.lines[at];
    let mut cells = vec![' '; plan.last + 1];
    for &(column, from, to) in &plan.guides {
        if (from..to).contains(&at) {
            cells[column] = '│';
        }
    }
    for (c, ch) in line.label.chars().enumerate() {
        cells[2 * line.depth + c] = ch;
    }
    let text = line.text();
    match line.right {
        Right::Rail => cells[text + 1..].fill('═'),
        Right::Stub => {
            cells[text + 1] = '─';
            cells[text + 2] = '■';
        }
        Right::Net(own) => cells[plan.width..plan.column(plan.nets[own].lane)].fill('─'),
        Right::Nothing => {}
    }
    for (n, net) in plan.nets.iter().enumerate() {
        let (first, last) = net.range();
        if (first..=last).contains(&at) {
            let own = line.right == Right::Net(n);
            cells[plan.column(net.lane)] = glyph(net, at, own);
        }
    }
    cells
}

/// What stands in the lane of `net` on line `at`, which the net spans;
/// `own` if the line is one of the net's transitions.
fn glyph(net: &Net, at: usize, own: bool) -> char {
    let (first, last) = net.range();
    if at == net.rail {
        let above = net.sources.iter().any(|&s| s < at);
        let below = net.sources.iter().any(|&s| s > at);
        return match (net.history, above, below) {
            (true, _, _) => 'H',
            (false, true, true) => '◆',
            (false, true, false) => '▼',
            (false, false, _) => '▲',
        };
    }
    match (own, at == first, at == last) {
        (false, _, _) => '│',
        (true, true, _) => '┐',
        (true, false, true) => '┘',
        (true, false, false) => '┤',
    }
}

/// Compare the drawing of `rows` as `view` shows it with the file at
/// `path`, the snapshot kept beside the declaration and reviewed with
/// it. With `LONGSHORE_REDRAW=1` in the environment the file is written
/// instead.
///
/// # Errors
/// The file cannot be read or written, or it differs from the drawing:
/// the first line that differs, as it is drawn and as the file has it.
pub fn check_drawing(rows: &[Row], view: &View<'_>, path: &Path) -> Result<(), String> {
    let drawn = draw(rows, view);
    if std::env::var_os("LONGSHORE_REDRAW").is_some_and(|v| v == "1") {
        return std::fs::write(path, drawn).map_err(|e| format!("{}: {e}", path.display()));
    }
    let kept = std::fs::read_to_string(path).map_err(|e| {
        format!(
            "{}: {e}; LONGSHORE_REDRAW=1 writes the drawing",
            path.display()
        )
    })?;
    if kept == drawn {
        return Ok(());
    }
    // The first line that differs, split as the drawing ends its lines:
    // a line one side has not got is shown as none, and one that differs
    // in how it ends shows its end.
    let (mut now, mut was) = (drawn.split_inclusive('\n'), kept.split_inclusive('\n'));
    let mut at = 1;
    let (drawn_line, kept_line) = loop {
        match (now.next(), was.next()) {
            (a, b) if a != b => break (a, b),
            (None, _) | (_, None) => break (None, None),
            (Some(_), Some(_)) => at += 1,
        }
    };
    Err(format!(
        "{} is not the drawing; its line {at} differs:\n  drawn: {drawn_line:?}\n  kept:  {kept_line:?}\nLONGSHORE_REDRAW=1 writes the drawing, to be reviewed with the declaration",
        path.display(),
    ))
}
