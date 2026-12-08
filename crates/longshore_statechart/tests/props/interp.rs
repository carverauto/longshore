// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! An interpreter of a machine's rows: the contract's S1 written a second
//! time, from its text, with none of the crate's dispatch. It looks every
//! name up as it goes and allocates freely, so that it is easy to read
//! against the contract; the machines `statechart!` generates are held
//! to what it does.

use longshore_statechart::{Kind, Memory, Outcome, Row, NO_ROW};
use std::collections::BTreeMap;

/// What a machine's guards and actions are run on: a context, with its
/// methods found by name.
pub trait World {
    /// The machine's event.
    type Ev;
    /// The guard `name`.
    fn guard(&self, name: &str, ev: &Self::Ev) -> bool;
    /// The action `name` of a transition or of a choice.
    fn act(&mut self, name: &str, ev: &Self::Ev);
    /// The action `name` of an entry, an exit or an initial transition.
    fn edge(&mut self, name: &str);
}

/// A machine interpreted: its leaf, what its histories remember, the
/// states that are active, and what it counted (S4).
#[derive(Debug)]
pub struct Interp<'a> {
    /// The machine's rows.
    pub rows: &'a [Row],
    /// The row of the current leaf state.
    pub leaf: usize,
    /// For a state with history, by its row: the state it remembers.
    pub memory: BTreeMap<usize, usize>,
    /// The rows of the states entered and not exited, outermost first.
    pub active: Vec<usize>,
    /// How often each row was taken.
    pub counts: Vec<u64>,
    /// How often a signal arrived in a leaf and no state handled it.
    pub unhandled: BTreeMap<(usize, String), u64>,
}

impl<'a> Interp<'a> {
    /// The parent of the state at row `s`.
    fn parent(&self, s: usize) -> Option<usize> {
        let up = self.rows[s].up;
        (up != NO_ROW).then_some(up as usize)
    }

    /// The state at row `s` and the states above it, innermost first.
    fn up_from(&self, s: usize) -> Vec<usize> {
        let mut path = vec![s];
        while let Some(up) = self.parent(path[path.len() - 1]) {
            path.push(up);
        }
        path
    }

    /// The rows of the state at row `s`, its own items: up to the next
    /// state.
    fn items(&self, s: usize) -> impl Iterator<Item = usize> + '_ {
        (s + 1..self.rows.len()).take_while(|&i| self.rows[i].kind != Kind::State)
    }

    /// The row of the state's item of `kind`, if it has one.
    fn item(&self, s: usize, kind: Kind) -> Option<usize> {
        self.items(s).find(|&i| self.rows[i].kind == kind)
    }

    /// Enter the state at row `s`: its entry action, and every state
    /// above it that declares history remembers which substate.
    fn enter<W: World>(&mut self, w: &mut W, s: usize) {
        assert_eq!(
            self.active.last().copied(),
            self.parent(s),
            "entered under its parent"
        );
        self.active.push(s);
        self.counts[s] += 1;
        if let Some(entry) = self.item(s, Kind::Entry) {
            w.edge(self.rows[entry].action);
        }
        let path = self.up_from(s);
        for (below, &above) in path.iter().zip(&path[1..]) {
            match self.item(above, Kind::History).map(|h| self.rows[h].memory) {
                // The direct substate on the way to `s`.
                Some(Memory::Shallow) => drop(self.memory.insert(above, *below)),
                // The state entered last: in the end, the leaf.
                Some(Memory::Deep) => drop(self.memory.insert(above, s)),
                Some(Memory::None) | None => {}
            }
        }
    }

    /// Exit the innermost active state: its exit action.
    fn exit<W: World>(&mut self, w: &mut W) {
        let s = self.active.pop().unwrap();
        if let Some(exit) = self.item(s, Kind::Exit) {
            w.edge(self.rows[exit].action);
        }
    }

    /// Enter the states from below the state `from`, or from the
    /// outermost with none, down to `to`.
    fn enter_down<W: World>(&mut self, w: &mut W, from: Option<usize>, to: usize) {
        let mut path = self.up_from(to);
        if let Some(from) = from {
            let at = path.iter().position(|&s| s == from).unwrap();
            path.truncate(at);
        }
        for &s in path.iter().rev() {
            self.enter(w, s);
        }
    }

    /// From the state `at`, where a transition came to rest: its initial
    /// transition, and those of where that leads, to a leaf.
    fn settle<W: World>(&mut self, w: &mut W, mut at: usize) {
        while let Some(initial) = self.item(at, Kind::Initial) {
            self.counts[initial] += 1;
            if !self.rows[initial].action.is_empty() {
                w.edge(self.rows[initial].action);
            }
            let to = self.rows[initial].to as usize;
            self.enter_down(w, Some(at), to);
            at = to;
        }
        self.leaf = at;
    }

    /// The history of the state `at`, which is active: its default with
    /// nothing remembered; the remembered substate and its initial
    /// transitions (shallow); the states down to the remembered leaf
    /// (deep).
    fn recall<W: World>(&mut self, w: &mut W, at: usize) {
        let history = self.item(at, Kind::History).unwrap();
        match (self.memory.get(&at).copied(), self.rows[history].memory) {
            (None, _) => {
                self.counts[history] += 1;
                let to = self.rows[history].to as usize;
                self.enter_down(w, Some(at), to);
                self.settle(w, to);
            }
            (Some(kept), Memory::Deep) => {
                self.enter_down(w, Some(at), kept);
                self.leaf = kept;
            }
            (Some(kept), Memory::Shallow | Memory::None) => {
                self.enter_down(w, Some(at), kept);
                self.settle(w, kept);
            }
        }
    }

    /// Start the machine whose rows are `rows`: the top initial
    /// transition's action, its target entered from the outermost state
    /// down, and initial transitions to a leaf.
    pub fn start<W: World>(rows: &'a [Row], w: &mut W) -> Self {
        let mut machine = Interp {
            rows,
            leaf: 0,
            memory: BTreeMap::new(),
            active: Vec::new(),
            counts: vec![0; rows.len()],
            unhandled: BTreeMap::new(),
        };
        machine.counts[0] += 1;
        if !rows[0].action.is_empty() {
            w.edge(rows[0].action);
        }
        let to = rows[0].to as usize;
        machine.enter_down(w, None, to);
        machine.settle(w, to);
        machine
    }

    /// The outcome of the row `at` for this event: itself, or, of a
    /// choice, that of its first branch whose guard holds, `[else]`
    /// taking what none did. An action before a choice runs before its
    /// guards.
    fn outcome<W: World>(&self, w: &mut W, ev: &W::Ev, mut at: usize) -> usize {
        while self.rows[at].outcome == Outcome::Choice {
            if !self.rows[at].action.is_empty() {
                w.act(self.rows[at].action, ev);
            }
            let depth = self.rows[at].depth + 1;
            let branches = (at + 1..self.rows.len())
                .take_while(|&i| self.rows[i].kind != Kind::State && self.rows[i].depth >= depth)
                .filter(|&i| self.rows[i].depth == depth);
            let mut taken = None;
            for branch in branches {
                let name = self.rows[branch].name;
                if name == "else" || w.guard(name, ev) {
                    taken = Some(branch);
                    break;
                }
            }
            at = taken.unwrap();
        }
        at
    }

    /// Run one event to completion: the row of the outcome that ended
    /// it, or none if no state handled its signal.
    pub fn dispatch<W: World>(&mut self, w: &mut W, signal: &str, ev: &W::Ev) -> Option<u16> {
        let mut state = Some(self.leaf);
        while let Some(s) = state {
            let named = self.items(s).find(|&i| {
                let row = &self.rows[i];
                row.depth == 0
                    && matches!(row.kind, Kind::Transition | Kind::Choice)
                    && row.triggers.contains(&signal)
            });
            // A state that does not name the signal leaves it to its
            // parent, as `pass` does.
            let Some(head) = named else {
                state = self.parent(s);
                continue;
            };
            let end = self.outcome(w, ev, head);
            self.counts[end] += 1;
            let row = self.rows[end];
            match row.outcome {
                Outcome::Pass => {
                    state = self.parent(s);
                    continue;
                }
                Outcome::Internal => {
                    if !row.action.is_empty() {
                        w.act(row.action, ev);
                    }
                }
                Outcome::Target | Outcome::History => self.go(w, ev, s, &row),
                Outcome::None | Outcome::Choice => unreachable!("an outcome ends an event"),
            }
            return u16::try_from(end).ok();
        }
        *self
            .unhandled
            .entry((self.leaf, signal.to_owned()))
            .or_insert(0) += 1;
        None
    }

    /// A transition from the source `s` by the row `row`: the exits, the
    /// row's action, the entries, by S1's table; then the target's
    /// history, or its initial transition.
    fn go<W: World>(&mut self, w: &mut W, ev: &W::Ev, s: usize, row: &Row) {
        let t = row.to as usize;
        let above_s = self.up_from(s);
        let above_t = self.up_from(t);
        // The states that are left: down to, and with, `keep`.
        let (keep, from) = if t == s {
            // Itself: exited and entered.
            (self.parent(s), self.parent(s))
        } else if above_t.contains(&s) {
            // Below the source.
            (Some(s), Some(s))
        } else if above_s.contains(&t) {
            // Above the source: nothing is entered.
            (Some(t), Some(t))
        } else {
            // Elsewhere: up to their least common ancestor.
            let common = above_s.iter().copied().find(|a| above_t.contains(a));
            (common, common)
        };
        while self.active.last().copied() != keep {
            self.exit(w);
        }
        if !row.action.is_empty() {
            w.act(row.action, ev);
        }
        if self.active.last().copied() != Some(t) {
            self.enter_down(w, from, t);
        }
        if row.outcome == Outcome::History {
            self.recall(w, t);
        } else {
            self.settle(w, t);
        }
    }

    /// The name of the current leaf state.
    pub fn leaf_name(&self) -> &'static str {
        self.rows[self.leaf].name
    }

    /// Whether the active states are the leaf and the states above it.
    pub fn active_is_the_path_to_the_leaf(&self) -> bool {
        let mut path = self.up_from(self.leaf);
        path.reverse();
        path == self.active
    }
}
