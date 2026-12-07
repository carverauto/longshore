// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `QHsmTst` written by hand in the shape `statechart!` expands to: a
//! `match` on the state and the signal that falls through to the parent,
//! and a transition's exits and entries walked along the parents.

use super::{code, Signal, Tally};

/// The machine's states.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum St {
    S,
    S1,
    S11,
    S2,
    S21,
    S211,
}

/// What a state does with a signal.
enum Out {
    /// An action, and what it sets the variable to; no state changes.
    Internal(u64, Option<bool>),
    /// A transition: its target, its action, and what that sets.
    Go(St, u64, Option<bool>),
    /// Nothing: the signal is its parent's.
    Up,
}

const fn parent(st: St) -> Option<St> {
    match st {
        St::S => None,
        St::S1 | St::S2 => Some(St::S),
        St::S11 => Some(St::S1),
        St::S21 => Some(St::S2),
        St::S211 => Some(St::S21),
    }
}

/// A state's initial transition: its target and its action.
const fn initial(st: St) -> Option<(St, u64)> {
    match st {
        St::S => Some((St::S11, code::S_INIT)),
        St::S1 => Some((St::S11, code::S1_INIT)),
        St::S2 => Some((St::S211, code::S2_INIT)),
        St::S21 => Some((St::S211, code::S21_INIT)),
        St::S11 | St::S211 => None,
    }
}

fn enter(tally: &mut Tally, st: St) {
    tally.note(match st {
        St::S => code::S_ENTRY,
        St::S1 => code::S1_ENTRY,
        St::S11 => code::S11_ENTRY,
        St::S2 => code::S2_ENTRY,
        St::S21 => code::S21_ENTRY,
        St::S211 => code::S211_ENTRY,
    });
}

fn exit(tally: &mut Tally, st: St) {
    tally.note(match st {
        St::S => code::S_EXIT,
        St::S1 => code::S1_EXIT,
        St::S11 => code::S11_EXIT,
        St::S2 => code::S2_EXIT,
        St::S21 => code::S21_EXIT,
        St::S211 => code::S211_EXIT,
    });
}

/// Whether `below` lies under `above`.
fn under(below: St, above: St) -> bool {
    let mut at = parent(below);
    while let Some(st) = at {
        if st == above {
            return true;
        }
        at = parent(st);
    }
    false
}

/// Enter the states from below `from`, or from the outermost with none,
/// down to `to`.
fn enter_down(tally: &mut Tally, from: Option<St>, to: St) {
    let mut path = [to; 4];
    let mut count = 0;
    let mut at = Some(to);
    while let Some(st) = at {
        if at == from {
            break;
        }
        path[count] = st;
        count += 1;
        at = parent(st);
    }
    for &st in path[..count].iter().rev() {
        enter(tally, st);
    }
}

/// `QHsmTst`, by hand.
pub struct ByHand {
    leaf: St,
}

impl ByHand {
    /// Start the machine.
    pub fn start(tally: &mut Tally) -> ByHand {
        tally.note(code::TOP_INIT);
        enter_down(tally, None, St::S2);
        let mut machine = ByHand { leaf: St::S2 };
        machine.settle(tally);
        machine
    }

    /// Whether the machine is in `s211`.
    pub fn in_s211(&self) -> bool {
        self.leaf == St::S211
    }

    /// From where a transition came to rest, by initial transitions to a
    /// leaf.
    fn settle(&mut self, tally: &mut Tally) {
        while let Some((to, action)) = initial(self.leaf) {
            tally.note(action);
            enter_down(tally, Some(self.leaf), to);
            self.leaf = to;
        }
    }

    /// What `state` does with `signal`.
    fn outcome(tally: &Tally, state: St, signal: Signal) -> Out {
        match (state, signal) {
            (St::S, Signal::I) if tally.foo => Out::Internal(code::S_I, Some(false)),
            (St::S, Signal::E) => Out::Go(St::S11, code::S_E, None),
            (St::S1, Signal::I) => Out::Internal(code::S1_I, None),
            (St::S1, Signal::D) if !tally.foo => Out::Go(St::S, code::S1_D, Some(true)),
            (St::S1, Signal::A) => Out::Go(St::S1, code::S1_A, None),
            (St::S1, Signal::B) => Out::Go(St::S11, code::S1_B, None),
            (St::S1, Signal::F) => Out::Go(St::S211, code::S1_F, None),
            (St::S1, Signal::C) => Out::Go(St::S2, code::S1_C, None),
            (St::S11, Signal::H) => Out::Go(St::S, code::S11_H, None),
            (St::S11, Signal::D) if tally.foo => Out::Go(St::S1, code::S11_D, Some(false)),
            (St::S11, Signal::G) => Out::Go(St::S211, code::S11_G, None),
            (St::S2, Signal::I) if !tally.foo => Out::Internal(code::S2_I, Some(true)),
            (St::S2, Signal::F) => Out::Go(St::S11, code::S2_F, None),
            (St::S2, Signal::C) => Out::Go(St::S1, code::S2_C, None),
            (St::S21, Signal::G) => Out::Go(St::S1, code::S21_G, None),
            (St::S21, Signal::A) => Out::Go(St::S21, code::S21_A, None),
            (St::S21, Signal::B) => Out::Go(St::S211, code::S21_B, None),
            (St::S211, Signal::H) => Out::Go(St::S, code::S211_H, None),
            (St::S211, Signal::D) => Out::Go(St::S21, code::S211_D, None),
            (
                St::S | St::S1 | St::S11 | St::S2 | St::S21 | St::S211,
                Signal::A
                | Signal::B
                | Signal::C
                | Signal::D
                | Signal::E
                | Signal::F
                | Signal::G
                | Signal::H
                | Signal::I,
            ) => Out::Up,
        }
    }

    /// Dispatch one event.
    #[inline]
    pub fn dispatch(&mut self, tally: &mut Tally, signal: Signal) {
        let mut state = Some(self.leaf);
        while let Some(source) = state {
            match Self::outcome(tally, source, signal) {
                Out::Up => state = parent(source),
                Out::Internal(action, sets) => {
                    tally.foo = sets.unwrap_or(tally.foo);
                    tally.note(action);
                    return;
                }
                Out::Go(target, action, sets) => {
                    return self.go(tally, (source, target), action, sets);
                }
            }
        }
    }

    /// A transition: the exits, its action, the entries, and initial
    /// transitions to a leaf.
    fn go(
        &mut self,
        tally: &mut Tally,
        (source, target): (St, St),
        action: u64,
        sets: Option<bool>,
    ) {
        // The innermost state that stays, if any.
        let keep = if target == source {
            parent(source)
        } else if under(target, source) {
            Some(source)
        } else if under(source, target) {
            Some(target)
        } else {
            let mut common = parent(source);
            while let Some(st) = common {
                if under(target, st) {
                    break;
                }
                common = parent(st);
            }
            common
        };
        let mut at = Some(self.leaf);
        while let Some(st) = at {
            if at == keep {
                break;
            }
            exit(tally, st);
            at = parent(st);
        }
        tally.foo = sets.unwrap_or(tally.foo);
        tally.note(action);
        enter_down(tally, keep, target);
        self.leaf = target;
        self.settle(tally);
    }
}
