// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `QHsmTst` flattened by leaf: one `match` on the leaf it is in and the
//! signal, each transition's actions written out in their order. The
//! machine rests only in `s11` or in `s211`.

use super::{code, Signal, Tally};

const S11_A: &[u64] = &[
    code::S11_EXIT,
    code::S1_EXIT,
    code::S1_A,
    code::S1_ENTRY,
    code::S1_INIT,
    code::S11_ENTRY,
];
const S11_B: &[u64] = &[code::S11_EXIT, code::S1_B, code::S11_ENTRY];
const S11_C: &[u64] = &[
    code::S11_EXIT,
    code::S1_EXIT,
    code::S1_C,
    code::S2_ENTRY,
    code::S2_INIT,
    code::S21_ENTRY,
    code::S211_ENTRY,
];
const S11_D_FOO: &[u64] = &[code::S11_EXIT, code::S11_D, code::S1_INIT, code::S11_ENTRY];
const S11_D: &[u64] = &[
    code::S11_EXIT,
    code::S1_EXIT,
    code::S1_D,
    code::S_INIT,
    code::S1_ENTRY,
    code::S11_ENTRY,
];
const S11_E: &[u64] = &[
    code::S11_EXIT,
    code::S1_EXIT,
    code::S_E,
    code::S1_ENTRY,
    code::S11_ENTRY,
];
const S11_F: &[u64] = &[
    code::S11_EXIT,
    code::S1_EXIT,
    code::S1_F,
    code::S2_ENTRY,
    code::S21_ENTRY,
    code::S211_ENTRY,
];
const S11_G: &[u64] = &[
    code::S11_EXIT,
    code::S1_EXIT,
    code::S11_G,
    code::S2_ENTRY,
    code::S21_ENTRY,
    code::S211_ENTRY,
];
const S11_H: &[u64] = &[
    code::S11_EXIT,
    code::S1_EXIT,
    code::S11_H,
    code::S_INIT,
    code::S1_ENTRY,
    code::S11_ENTRY,
];
const S11_I: &[u64] = &[code::S1_I];
const S211_A: &[u64] = &[
    code::S211_EXIT,
    code::S21_EXIT,
    code::S21_A,
    code::S21_ENTRY,
    code::S21_INIT,
    code::S211_ENTRY,
];
const S211_B: &[u64] = &[code::S211_EXIT, code::S21_B, code::S211_ENTRY];
const S211_C: &[u64] = &[
    code::S211_EXIT,
    code::S21_EXIT,
    code::S2_EXIT,
    code::S2_C,
    code::S1_ENTRY,
    code::S1_INIT,
    code::S11_ENTRY,
];
const S211_D: &[u64] = &[
    code::S211_EXIT,
    code::S211_D,
    code::S21_INIT,
    code::S211_ENTRY,
];
const S211_E: &[u64] = &[
    code::S211_EXIT,
    code::S21_EXIT,
    code::S2_EXIT,
    code::S_E,
    code::S1_ENTRY,
    code::S11_ENTRY,
];
const S211_F: &[u64] = &[
    code::S211_EXIT,
    code::S21_EXIT,
    code::S2_EXIT,
    code::S2_F,
    code::S1_ENTRY,
    code::S11_ENTRY,
];
const S211_G: &[u64] = &[
    code::S211_EXIT,
    code::S21_EXIT,
    code::S2_EXIT,
    code::S21_G,
    code::S1_ENTRY,
    code::S1_INIT,
    code::S11_ENTRY,
];
const S211_H: &[u64] = &[
    code::S211_EXIT,
    code::S21_EXIT,
    code::S2_EXIT,
    code::S211_H,
    code::S_INIT,
    code::S1_ENTRY,
    code::S11_ENTRY,
];
const S211_I_FOO: &[u64] = &[code::S_I];
const S211_I: &[u64] = &[code::S2_I];
const START: &[u64] = &[
    code::TOP_INIT,
    code::S_ENTRY,
    code::S2_ENTRY,
    code::S2_INIT,
    code::S21_ENTRY,
    code::S211_ENTRY,
];

/// `QHsmTst`, flattened.
pub struct Flat {
    s211: bool,
}

impl Flat {
    /// Start the machine.
    pub fn start(tally: &mut Tally) -> Flat {
        for &action in START {
            tally.note(action);
        }
        Flat { s211: true }
    }

    /// Whether the machine is in `s211`.
    pub fn in_s211(&self) -> bool {
        self.s211
    }

    /// In `s11`: a signal's actions, whether it ends in `s211`, and what
    /// it sets the variable to, `set` being what it is.
    fn in_s11(set: bool, signal: Signal) -> (&'static [u64], bool, bool) {
        match signal {
            Signal::A => (S11_A, false, set),
            Signal::B => (S11_B, false, set),
            Signal::C => (S11_C, true, set),
            Signal::D if set => (S11_D_FOO, false, false),
            Signal::D => (S11_D, false, true),
            Signal::E => (S11_E, false, set),
            Signal::F => (S11_F, true, set),
            Signal::G => (S11_G, true, set),
            Signal::H => (S11_H, false, set),
            Signal::I => (S11_I, false, set),
        }
    }

    /// In `s211`: the same.
    fn in_s211_on(set: bool, signal: Signal) -> (&'static [u64], bool, bool) {
        match signal {
            Signal::A => (S211_A, true, set),
            Signal::B => (S211_B, true, set),
            Signal::C => (S211_C, false, set),
            Signal::D => (S211_D, true, set),
            Signal::E => (S211_E, false, set),
            Signal::F => (S211_F, false, set),
            Signal::G => (S211_G, false, set),
            Signal::H => (S211_H, false, set),
            Signal::I if set => (S211_I_FOO, true, false),
            Signal::I => (S211_I, true, true),
        }
    }

    /// Dispatch one event.
    #[inline]
    pub fn dispatch(&mut self, tally: &mut Tally, signal: Signal) {
        let (actions, s211, set) = if self.s211 {
            Self::in_s211_on(tally.foo, signal)
        } else {
            Self::in_s11(tally.foo, signal)
        };
        tally.foo = set;
        for &action in actions {
            tally.note(action);
        }
        self.s211 = s211;
    }
}
