// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Graphs made at random, each one the notation's rules accept
//! (`checked` is run on it): the interpreter run on one keeps S1's
//! invariants, and its drawing keeps S5's, whole or folded.

use super::interp::{Interp, World};
use hegel::generators as gs;
use hegel::TestCase;
use longshore_statechart::{draw, to_qmodel, Counts, Graph, Kind, Memory, Outcome, Row, View};
use std::cell::Cell;

/// The rows of a graph made here: exactly.
pub(super) const ROWS: usize = 64;
/// The most states of one.
const STATES_MOST: usize = 8;
const SIGNALS: [&str; 5] = ["A", "B", "C", "D", "E"];
const GUARDS: [&str; 3] = ["g0", "g1", "g2"];
const ACTIONS: [&str; 3] = ["x0", "x1", "x2"];
const NAMES: [&str; STATES_MOST] = ["a", "b", "c", "d", "e", "f", "g", "h"];

fn below(tc: &TestCase, n: usize) -> usize {
    tc.draw(gs::integers::<usize>().min_value(0).max_value(n - 1))
}

fn coin(tc: &TestCase) -> bool {
    tc.draw(gs::booleans())
}

/// An action's name, or none.
fn action(tc: &TestCase) -> &'static str {
    if coin(tc) {
        ACTIONS[below(tc, ACTIONS.len())]
    } else {
        ""
    }
}

/// A name that lives as long as the graph's rows must.
fn leaked(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

/// The states of a graph to be: each one's parent, in an order that is
/// depth first, and what follows from it.
struct Tree {
    parent: Vec<Option<usize>>,
}

impl Tree {
    fn random(tc: &TestCase) -> Tree {
        let count = 1 + below(tc, STATES_MOST);
        let mut parent = Vec::new();
        let mut path: Vec<usize> = Vec::new();
        for state in 0..count {
            // Under one of the states on the way to the last, or on top.
            let depth = below(tc, path.len().min(3) + 1);
            path.truncate(depth);
            parent.push(path.last().copied());
            path.push(state);
        }
        Tree { parent }
    }

    fn is_below(&self, state: usize, above: usize) -> bool {
        let mut at = self.parent[state];
        while let Some(up) = at {
            if up == above {
                return true;
            }
            at = self.parent[up];
        }
        false
    }

    fn descendants(&self, above: usize) -> Vec<usize> {
        (0..self.parent.len())
            .filter(|&s| self.is_below(s, above))
            .collect()
    }

    fn children(&self, above: usize) -> Vec<usize> {
        (0..self.parent.len())
            .filter(|&s| self.parent[s] == Some(above))
            .collect()
    }
}

/// A graph being made, with the rows it has and may still take.
struct Making {
    graph: Graph<ROWS>,
    used: usize,
    /// The rows the states still to come cannot do without.
    owed: usize,
    /// The states that declare a history.
    histories: Vec<usize>,
}

impl Making {
    /// Whether `more` rows may be taken beyond what is owed.
    fn room(&self, more: usize) -> bool {
        self.used + self.owed + more <= ROWS
    }

    /// An outcome that leads somewhere or nowhere, never to the parent:
    /// its kind, and its target.
    fn outcome(&self, tc: &TestCase, states: usize) -> (Outcome, &'static str) {
        match below(tc, 4) {
            0 if !self.histories.is_empty() => {
                let to = self.histories[below(tc, self.histories.len())];
                (Outcome::History, NAMES[to])
            }
            1 => (Outcome::Internal, ""),
            _ => (Outcome::Target, NAMES[below(tc, states)]),
        }
    }

    /// A choice's branches at nesting `depth`: guards that differ, then
    /// `[else]`. A branch may leave the event to the parent where no
    /// action came before, and `[else]` never does, so that not every
    /// outcome does.
    fn branches(&mut self, tc: &TestCase, states: usize, depth: u8, acted: bool) {
        let guarded = 1 + below(tc, 2);
        for &guard in GUARDS.iter().take(guarded) {
            if depth == 1 && self.room(4) && below(tc, 4) == 0 {
                let before = action(tc);
                self.graph = self.graph.branch(guard, Outcome::Choice, "", before, depth);
                self.used += 1;
                self.branches(tc, states, depth + 1, acted || !before.is_empty());
            } else if !acted && below(tc, 4) == 0 {
                self.graph = self.graph.branch(guard, Outcome::Pass, "", "", depth);
                self.used += 1;
            } else {
                let (outcome, target) = self.outcome(tc, states);
                self.graph = self.graph.branch(guard, outcome, target, action(tc), depth);
                self.used += 1;
            }
        }
        let (outcome, target) = self.outcome(tc, states);
        self.graph = self
            .graph
            .branch("else", outcome, target, action(tc), depth);
        self.used += 1;
    }

    /// The transitions of a state on some of the signals.
    fn transitions(&mut self, tc: &TestCase, states: usize) {
        for &signal in &SIGNALS {
            if below(tc, 3) != 0 {
                continue;
            }
            let triggers: &'static [&'static str] = Vec::leak(vec![signal]);
            if self.room(8) && below(tc, 3) == 0 {
                let before = action(tc);
                self.graph = self.graph.on(triggers, Outcome::Choice, "", before);
                self.used += 1;
                self.branches(tc, states, 1, !before.is_empty());
            } else if self.room(1) {
                let (outcome, target) = self.outcome(tc, states);
                self.graph = self.graph.on(triggers, outcome, target, action(tc));
                self.used += 1;
            }
        }
    }
}

/// A graph of `ROWS` rows that keeps every rule, and how many states it
/// has.
pub(super) fn graph(tc: &TestCase) -> (Graph<ROWS>, usize) {
    let tree = Tree::random(tc);
    let states = tree.parent.len();
    let first = below(tc, states);
    // A state's own row, an initial transition if it has substates, and
    // in the first state a transition to every other, so that each is
    // reached.
    let needs = |s: usize| {
        1 + usize::from(!tree.children(s).is_empty()) + if s == first { states - 1 } else { 0 }
    };
    let mut making = Making {
        graph: Graph::new().top(NAMES[first], action(tc)),
        used: 1,
        owed: (0..states).map(needs).sum(),
        histories: Vec::new(),
    };
    for s in 0..states {
        let (children, below_s) = (tree.children(s), tree.descendants(s));
        making.owed -= needs(s);
        making.graph = making
            .graph
            .place(NAMES[s], tree.parent[s].map_or("", |p| NAMES[p]));
        making.used += 1;
        for kind in [Kind::Entry, Kind::Exit] {
            if making.room(needs(s)) && coin(tc) {
                making.graph = making.graph.edge(kind, ACTIONS[below(tc, ACTIONS.len())]);
                making.used += 1;
            }
        }
        if !children.is_empty() {
            let to = below_s[below(tc, below_s.len())];
            making.graph = making.graph.begin(NAMES[to], action(tc));
            making.used += 1;
            if making.room(needs(s)) && coin(tc) {
                let (memory, default) = if coin(tc) {
                    (Memory::Shallow, children[below(tc, children.len())])
                } else {
                    (Memory::Deep, below_s[below(tc, below_s.len())])
                };
                making.graph = making.graph.recall(memory, NAMES[default]);
                making.used += 1;
                making.histories.push(s);
            }
        }
        if s == first {
            for other in (0..states).filter(|&o| o != first) {
                let reach: &'static [&'static str] = Vec::leak(vec![leaked(format!("R{other}"))]);
                making.graph = making.graph.on(reach, Outcome::Target, NAMES[other], "");
                making.used += 1;
            }
        }
        making.transitions(tc, states);
    }
    // The last state takes what rows are left: signals it does nothing on.
    for pad in making.used..ROWS {
        let unused: &'static [&'static str] = Vec::leak(vec![leaked(format!("P{pad}"))]);
        making.graph = making.graph.on(unused, Outcome::Internal, "", "");
    }
    (making.graph.checked(), states)
}

/// A context for a graph made here: guards answer from a list drawn
/// beforehand, and every action is written down.
struct Anything {
    answers: Vec<bool>,
    asked: Cell<usize>,
    ran: Vec<String>,
}

impl World for Anything {
    type Ev = ();
    fn guard(&self, _name: &str, (): &()) -> bool {
        let at = self.asked.get();
        self.asked.set(at + 1);
        self.answers[at % self.answers.len()]
    }
    fn act(&mut self, name: &str, (): &()) {
        self.ran.push(name.to_owned());
    }
    fn edge(&mut self, name: &str) {
        self.ran.push(name.to_owned());
    }
}

/// Whether the state at row `state` has a substate.
fn has_substates(rows: &[Row], state: usize) -> bool {
    rows.iter()
        .any(|r| r.kind == Kind::State && r.up as usize == state)
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 400)]
fn the_interpreter_keeps_the_contracts_invariants_on_any_graph(tc: TestCase) {
    let (made, _) = graph(&tc);
    let rows = made.rows();
    let mut world = Anything {
        answers: (0..16).map(|_| coin(&tc)).collect(),
        asked: Cell::new(0),
        ran: Vec::new(),
    };
    let mut machine = Interp::start(rows, &mut world);
    let signals: Vec<&str> = rows
        .iter()
        .filter(|r| r.depth == 0)
        .flat_map(|r| r.triggers.iter().copied())
        .collect();
    for _ in 0..below(&tc, 40) {
        let signal = signals[below(&tc, signals.len())];
        let (leaf, ran) = (machine.leaf, world.ran.len());
        let taken = machine.dispatch(&mut world, signal, &());
        // It rests in a leaf, with the states above it active and no other.
        assert!(!has_substates(rows, machine.leaf));
        assert!(machine.active_is_the_path_to_the_leaf());
        match taken.map(|t| rows[t as usize]) {
            None => assert_eq!((machine.leaf, world.ran.len()), (leaf, ran), "unhandled"),
            Some(row) => {
                assert!(matches!(row.kind, Kind::Transition | Kind::Branch));
                match row.outcome {
                    // The target is active afterwards.
                    Outcome::Target | Outcome::History => {
                        assert!(machine.active.contains(&(row.to as usize)));
                    }
                    Outcome::Internal => assert_eq!(machine.leaf, leaf),
                    Outcome::None | Outcome::Pass | Outcome::Choice => {
                        panic!("no outcome that ends an event: {row:?}")
                    }
                }
            }
        }
    }
}

/// One net's stretch of a lane, from the cell at `from`, read downward:
/// it begins where a line turns down into the lane or on its rail, has
/// one end on a rail, and ends where a line turns up or on the rail.
/// Nets may follow one another in a lane without a cell between. The
/// cell after it.
fn net_ends(cells: &[char], from: usize) -> Option<usize> {
    let goes_on = |at: usize| matches!(cells.get(at), Some('│' | '┤' | '┘'));
    let mut rails = usize::from(matches!(cells[from], '▲' | 'H'));
    if !matches!(cells[from], '┐' | '▲' | 'H') || (rails == 1 && !goes_on(from + 1)) {
        return None;
    }
    let mut at = from + 1;
    loop {
        match cells.get(at)? {
            '│' | '┤' => {}
            // From above and from below: it goes on.
            '◆' if goes_on(at + 1) => rails += 1,
            // Into a history: from above, or from both.
            'H' if goes_on(at + 1) => rails += 1,
            'H' | '▼' => return (rails == 0).then_some(at + 1),
            '┘' => return (rails == 1).then_some(at + 1),
            _ => return None,
        }
        at += 1;
    }
}

/// The lane glyphs of a drawing hold together, column by column, and a
/// line turns into a lane from its left.
fn lanes_hold_together(drawn: &str) {
    let lines: Vec<Vec<char>> = drawn.lines().map(|l| l.chars().collect()).collect();
    let first = lines[0].iter().position(|&c| c == '─').unwrap() + 1;
    let widest = lines.iter().map(Vec::len).max().unwrap();
    for column in (first..widest).step_by(2) {
        let cells: Vec<char> = lines
            .iter()
            .map(|l| l.get(column).copied().unwrap_or(' '))
            .collect();
        let mut at = 0;
        while at < cells.len() {
            if matches!(cells[at], ' ' | '═' | '─') {
                at += 1;
                continue;
            }
            let Some(next) = net_ends(&cells, at) else {
                panic!("column {column}, from line {at}: {cells:?}\n{drawn}");
            };
            at = next;
        }
        for line in &lines {
            if matches!(line.get(column), Some('┐' | '┘' | '┤')) {
                assert_eq!(line[column - 1], '─', "column {column}\n{drawn}");
            }
        }
    }
}

#[hegel::test(derandomize = true, database = None::<String>, test_cases = 400)]
fn the_drawing_of_any_graph_holds_together_whole_and_folded(tc: TestCase) {
    let (made, states) = graph(&tc);
    let rows = made.rows();
    let whole = draw(rows, &View::new());
    // One line a row, and one turn into a lane for each row that leads
    // to a state.
    assert_eq!(whole.lines().count(), ROWS);
    let leading = rows
        .iter()
        .filter(|r| matches!(r.outcome, Outcome::Target | Outcome::History))
        .count();
    let turns = whole
        .chars()
        .filter(|c| matches!(c, '┐' | '┘' | '┤'))
        .count();
    assert_eq!(turns, leading, "{whole}");
    // A state's rail bears an arrowhead if a transition leads to it, and
    // an `H` if one enters its history: two nets, and never one lane.
    let lanes_from = whole
        .lines()
        .next()
        .unwrap()
        .chars()
        .position(|c| c == '─')
        .unwrap();
    for (line, (at, row)) in whole.lines().zip(rows.iter().enumerate()) {
        if row.kind != Kind::State {
            continue;
        }
        let into = |how: Outcome| rows.iter().any(|r| r.outcome == how && r.to as usize == at);
        let lanes: String = line.chars().skip(lanes_from).collect();
        let arrow = lanes.contains(['▼', '▲', '◆']);
        assert_eq!(arrow, into(Outcome::Target), "`{}`\n{whole}", row.name);
        assert_eq!(
            lanes.contains('H'),
            into(Outcome::History),
            "`{}`\n{whole}",
            row.name
        );
    }
    let folded: Vec<&str> = NAMES[..states]
        .iter()
        .copied()
        .filter(|_| coin(&tc))
        .collect();
    let counts = Counts::new((0..ROWS as u64).map(|i| i % 3).collect(), Vec::new());
    let views = [
        View::new(),
        View::new().briefs(false),
        View::new().fold(&folded),
        View::new().level(1 + tc.draw(gs::integers::<u8>().min_value(0).max_value(3))),
        View::new().fold(&folded).counts(&counts),
    ];
    for (at, view) in views.iter().enumerate() {
        let drawn = draw(rows, view);
        assert_eq!(drawn, draw(rows, view), "the same bytes again");
        assert!(drawn.ends_with('\n'));
        assert!(
            drawn.lines().all(|l| !l.is_empty() && l == l.trim_end()),
            "{drawn}"
        );
        // Counts stand to the right of the lanes; the lanes are judged
        // without them.
        if at < 4 {
            lanes_hold_together(&drawn);
        }
        let rails = drawn.lines().filter(|l| l.contains('═')).count();
        let shown = drawn.lines().count();
        assert!(rails >= 1 && rails <= states && shown <= ROWS, "{drawn}");
    }
    // The export names every state once.
    let exported = to_qmodel("Any", rows).unwrap();
    assert_eq!(exported.matches("<state name=").count(), states);
    // A state without a row is one element, closed where it opens.
    let alone = exported
        .lines()
        .filter(|l| l.starts_with("<state ") && l.ends_with("/>"))
        .count();
    assert_eq!(exported.matches("</state>").count() + alone, states);
}
