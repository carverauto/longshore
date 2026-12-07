// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A transition carried out (contract S1): the exits, the transition's
//! action, the entries, then initial transitions or history down to a
//! leaf. The generated machine gives its entry, exit and initial actions
//! as closures over its states' numbers; nothing here is a call through a
//! pointer.

use crate::graph::{Memory, NO_ROW};
use crate::tables::{Tables, NO_STATE};

/// What a machine does at its states, by their number.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Hooks<En, Ex, Be, Ma> {
    /// A state is entered: its entry action.
    pub enter: En,
    /// A state is exited: its exit action.
    pub exit: Ex,
    /// A state's initial transition is taken, or the machine's own for
    /// [`NO_STATE`]: its action.
    pub begin: Be,
    /// A row was taken.
    pub mark: Ma,
}

impl<En, Ex, Be, Ma> Hooks<En, Ex, Be, Ma> {
    /// What a machine does when a state is entered, when one is exited,
    /// when an initial transition is taken, and when a row is.
    pub const fn new(enter: En, exit: Ex, begin: Be, mark: Ma) -> Self {
        Self {
            enter,
            exit,
            begin,
            mark,
        }
    }
}

/// A transition: from the state that handles the event to its target,
/// through the target's history or not.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct Step {
    /// The state that handles the event.
    pub source: u8,
    /// The target.
    pub target: u8,
    /// Whether the target is entered through its history.
    pub history: bool,
}

impl Step {
    /// From `source`, the state that handles the event, to `target`,
    /// through its history or not.
    #[must_use]
    pub const fn new(source: u8, target: u8, history: bool) -> Self {
        Self {
            source,
            target,
            history,
        }
    }
}

/// What a state with history remembers: for each state above `leaf`, the
/// substate on the way to it (shallow) or `leaf` itself (deep).
fn remember<const S: usize>(t: &Tables<S>, memory: &mut [u8; S], leaf: u8) {
    let mut below = leaf;
    let mut at = t.parent[leaf as usize];
    while at != NO_STATE {
        match t.memory[at as usize] {
            Memory::Shallow => memory[at as usize] = below,
            Memory::Deep => memory[at as usize] = leaf,
            Memory::None => {}
        }
        below = at;
        at = t.parent[at as usize];
    }
}

/// Enter the states from below `above` down to `target`, outermost first.
fn enter_down<const S: usize, Cx: ?Sized>(
    t: &Tables<S>,
    cx: &mut Cx,
    (above, target): (u8, u8),
    enter: &impl Fn(&mut Cx, u8),
) {
    let (path, count) = t.path(above, target);
    for &state in &path[..count] {
        enter(cx, state);
    }
}

/// From `at`, just entered or active: through its history if asked, then
/// by initial transitions, down to a leaf; the leaf.
fn settle<const S: usize, Cx: ?Sized, En, Ex, Be, Ma>(
    t: &Tables<S>,
    memory: &mut [u8; S],
    cx: &mut Cx,
    (mut at, history): (u8, bool),
    hooks: &Hooks<En, Ex, Be, Ma>,
) -> u8
where
    En: Fn(&mut Cx, u8),
    Be: Fn(&mut Cx, u8),
    Ma: Fn(u16),
{
    let remembers = !matches!(t.memory[at as usize], Memory::None);
    if history && remembers {
        let kept = memory[at as usize];
        let to = if kept == NO_STATE {
            // Nothing remembered: the history's default.
            let row = t.history_row[at as usize];
            if row != NO_ROW {
                (hooks.mark)(row);
            }
            t.default[at as usize]
        } else {
            kept
        };
        enter_down(t, cx, (at, to), &hooks.enter);
        at = to;
    }
    while t.initial[at as usize] != NO_STATE {
        let to = t.initial[at as usize];
        (hooks.begin)(cx, at);
        enter_down(t, cx, (at, to), &hooks.enter);
        at = to;
    }
    remember(t, memory, at);
    at
}

/// Start a machine: its initial transition's action, its target entered
/// from the outermost state down, and initial transitions to a leaf.
pub fn start<const S: usize, Cx: ?Sized, En, Ex, Be, Ma>(
    t: &Tables<S>,
    memory: &mut [u8; S],
    cx: &mut Cx,
    hooks: &Hooks<En, Ex, Be, Ma>,
) -> u8
where
    En: Fn(&mut Cx, u8),
    Be: Fn(&mut Cx, u8),
    Ma: Fn(u16),
{
    (hooks.begin)(cx, NO_STATE);
    enter_down(t, cx, (NO_STATE, t.top), &hooks.enter);
    settle(t, memory, cx, (t.top, false), hooks)
}

/// Carry out `step` from the leaf `leaf`: exit actions from the leaf
/// outward, then `action`, then entry actions inward, then down to a
/// leaf; the new leaf.
pub fn transit<const S: usize, Cx: ?Sized, En, Ex, Be, Ma>(
    t: &Tables<S>,
    memory: &mut [u8; S],
    cx: &mut Cx,
    (leaf, step): (u8, Step),
    hooks: &Hooks<En, Ex, Be, Ma>,
    action: impl FnOnce(&mut Cx),
) -> u8
where
    En: Fn(&mut Cx, u8),
    Ex: Fn(&mut Cx, u8),
    Be: Fn(&mut Cx, u8),
    Ma: Fn(u16),
{
    let pivot = t.pivot(step.source, step.target);
    let mut at = leaf;
    while at != pivot && at != NO_STATE {
        (hooks.exit)(cx, at);
        at = t.parent[at as usize];
    }
    action(cx);
    enter_down(t, cx, (pivot, step.target), &hooks.enter);
    settle(t, memory, cx, (step.target, step.history), hooks)
}
