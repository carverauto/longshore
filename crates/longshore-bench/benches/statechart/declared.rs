// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `QHsmTst` declared with `statechart!`.

use super::{code, Signal, Tally};
use longshore_statechart::{signals, statechart, Event};

signals! {
    /// The machine's signals.
    pub enum Sig { A, B, C, D, E, F, G, H, I }
}

/// An event that is its signal.
#[derive(Clone, Copy, Debug)]
pub struct Ev(Sig);

impl Event for Ev {
    type Signal = Sig;
    fn signal(&self) -> Sig {
        self.0
    }
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "a machine hands its guards and actions the event by reference"
)]
impl Tally {
    fn is_foo(&self, _: &Ev) -> bool {
        self.foo
    }
    fn no_foo(&self, _: &Ev) -> bool {
        !self.foo
    }
    fn s_entry(&mut self) {
        self.note(code::S_ENTRY);
    }
    fn s_exit(&mut self) {
        self.note(code::S_EXIT);
    }
    fn s1_entry(&mut self) {
        self.note(code::S1_ENTRY);
    }
    fn s1_exit(&mut self) {
        self.note(code::S1_EXIT);
    }
    fn s11_entry(&mut self) {
        self.note(code::S11_ENTRY);
    }
    fn s11_exit(&mut self) {
        self.note(code::S11_EXIT);
    }
    fn s2_entry(&mut self) {
        self.note(code::S2_ENTRY);
    }
    fn s2_exit(&mut self) {
        self.note(code::S2_EXIT);
    }
    fn s21_entry(&mut self) {
        self.note(code::S21_ENTRY);
    }
    fn s21_exit(&mut self) {
        self.note(code::S21_EXIT);
    }
    fn s211_entry(&mut self) {
        self.note(code::S211_ENTRY);
    }
    fn s211_exit(&mut self) {
        self.note(code::S211_EXIT);
    }
    fn top_init(&mut self) {
        self.note(code::TOP_INIT);
    }
    fn s_init(&mut self) {
        self.note(code::S_INIT);
    }
    fn s1_init(&mut self) {
        self.note(code::S1_INIT);
    }
    fn s2_init(&mut self) {
        self.note(code::S2_INIT);
    }
    fn s21_init(&mut self) {
        self.note(code::S21_INIT);
    }
    fn s_e(&mut self, _: &Ev) {
        self.note(code::S_E);
    }
    fn s1_i(&mut self, _: &Ev) {
        self.note(code::S1_I);
    }
    fn s1_a(&mut self, _: &Ev) {
        self.note(code::S1_A);
    }
    fn s1_b(&mut self, _: &Ev) {
        self.note(code::S1_B);
    }
    fn s1_f(&mut self, _: &Ev) {
        self.note(code::S1_F);
    }
    fn s1_c(&mut self, _: &Ev) {
        self.note(code::S1_C);
    }
    fn s11_h(&mut self, _: &Ev) {
        self.note(code::S11_H);
    }
    fn s11_g(&mut self, _: &Ev) {
        self.note(code::S11_G);
    }
    fn s2_f(&mut self, _: &Ev) {
        self.note(code::S2_F);
    }
    fn s2_c(&mut self, _: &Ev) {
        self.note(code::S2_C);
    }
    fn s21_g(&mut self, _: &Ev) {
        self.note(code::S21_G);
    }
    fn s21_a(&mut self, _: &Ev) {
        self.note(code::S21_A);
    }
    fn s21_b(&mut self, _: &Ev) {
        self.note(code::S21_B);
    }
    fn s211_h(&mut self, _: &Ev) {
        self.note(code::S211_H);
    }
    fn s211_d(&mut self, _: &Ev) {
        self.note(code::S211_D);
    }
    fn s_i(&mut self, _: &Ev) {
        self.foo = false;
        self.note(code::S_I);
    }
    fn s1_d(&mut self, _: &Ev) {
        self.foo = true;
        self.note(code::S1_D);
    }
    fn s11_d(&mut self, _: &Ev) {
        self.foo = false;
        self.note(code::S11_D);
    }
    fn s2_i(&mut self, _: &Ev) {
        self.foo = true;
        self.note(code::S2_I);
    }
}

statechart! {
    machine QHsmTst, context Tally, event Ev, signal Sig;
    initial -> s2 / top_init;
    state s {
        entry / s_entry;
        exit / s_exit;
        initial -> s11 / s_init;
        I {
            [is_foo] / s_i;
            [else] pass;
        }
        E -> s11 / s_e;
    }
    state s1 : s {
        entry / s1_entry;
        exit / s1_exit;
        initial -> s11 / s1_init;
        I / s1_i;
        D {
            [no_foo] -> s / s1_d;
            [else] pass;
        }
        A -> s1 / s1_a;
        B -> s11 / s1_b;
        F -> s211 / s1_f;
        C -> s2 / s1_c;
    }
    state s11 : s1 {
        entry / s11_entry;
        exit / s11_exit;
        H -> s / s11_h;
        D {
            [is_foo] -> s1 / s11_d;
            [else] pass;
        }
        G -> s211 / s11_g;
    }
    state s2 : s {
        entry / s2_entry;
        exit / s2_exit;
        initial -> s211 / s2_init;
        I {
            [no_foo] / s2_i;
            [else] pass;
        }
        F -> s11 / s2_f;
        C -> s1 / s2_c;
    }
    state s21 : s2 {
        entry / s21_entry;
        exit / s21_exit;
        initial -> s211 / s21_init;
        G -> s1 / s21_g;
        A -> s21 / s21_a;
        B -> s211 / s21_b;
    }
    state s211 : s21 {
        entry / s211_entry;
        exit / s211_exit;
        H -> s / s211_h;
        D -> s21 / s211_d;
    }
}

/// Start the machine.
pub fn start(tally: &mut Tally) -> QHsmTst {
    QHsmTst::start(tally)
}

/// Dispatch one event.
#[inline]
pub fn dispatch(m: &mut QHsmTst, tally: &mut Tally, signal: Signal) {
    let sig = match signal {
        Signal::A => Sig::A,
        Signal::B => Sig::B,
        Signal::C => Sig::C,
        Signal::D => Sig::D,
        Signal::E => Sig::E,
        Signal::F => Sig::F,
        Signal::G => Sig::G,
        Signal::H => Sig::H,
        Signal::I => Sig::I,
    };
    let _: Option<Tran> = m.dispatch(tally, &Ev(sig));
}

/// Whether the machine is in `s211`, the other leaf being `s11`.
pub fn in_s211(m: QHsmTst) -> bool {
    m.leaf() == State::s211
}
