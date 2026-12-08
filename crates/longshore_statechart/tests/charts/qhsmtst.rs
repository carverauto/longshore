// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! `QHsmTst`, the machine made to test every topology of a transition
//! with up to four levels of states (M. Samek, "Practical UML Statecharts
//! in C/C++", 2nd ed., chapter 2). Where QP leaves an event to the
//! superstate, a choice whose guard does not hold and that has no
//! `else`, the declaration says `[else] pass;`.
//!
//! Transcribed from `models/qhsmtst.qmodel` of the notation's reference
//! implementation, <https://github.com/QuantumLeaps/ai-statechart>
//! (Copyright (c) 2026 Quantum Leaps, LLC; MIT License): its states,
//! transitions and their order, with a method named for what each action
//! and guard does in place of its code in C. The model's license, its
//! notice as it stands there, is `tests/LICENSE-ai-statechart`; it covers
//! this transcription and the machine's snapshots in `tests/model/`, its
//! drawings and its QModel export.

use longshore_statechart::{signals, statechart, Event};

signals! {
    /// The machine's signals.
    pub enum Sig { A, B, C, D, E, F, G, H, I, TERMINATE }
}

/// An event that is its signal.
#[derive(Clone, Copy, Debug)]
pub struct Ev(pub Sig);

impl Event for Ev {
    type Signal = Sig;
    fn signal(&self) -> Sig {
        self.0
    }
}

/// The machine's context: its one variable, and what it displayed.
#[derive(Debug, Default)]
pub struct Tst {
    /// The extended state variable.
    pub foo: bool,
    /// What was displayed, in order.
    pub out: Vec<&'static str>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "a machine hands its guards and actions the event by reference"
)]
impl Tst {
    fn say(&mut self, what: &'static str) {
        self.out.push(what);
    }
    pub fn top_init(&mut self) {
        self.say("top-INIT");
    }
    pub fn s_entry(&mut self) {
        self.say("s-ENTRY");
    }
    pub fn s_exit(&mut self) {
        self.say("s-EXIT");
    }
    pub fn s1_entry(&mut self) {
        self.say("s1-ENTRY");
    }
    pub fn s1_exit(&mut self) {
        self.say("s1-EXIT");
    }
    pub fn s11_entry(&mut self) {
        self.say("s11-ENTRY");
    }
    pub fn s11_exit(&mut self) {
        self.say("s11-EXIT");
    }
    pub fn s2_entry(&mut self) {
        self.say("s2-ENTRY");
    }
    pub fn s2_exit(&mut self) {
        self.say("s2-EXIT");
    }
    pub fn s21_entry(&mut self) {
        self.say("s21-ENTRY");
    }
    pub fn s21_exit(&mut self) {
        self.say("s21-EXIT");
    }
    pub fn s211_entry(&mut self) {
        self.say("s211-ENTRY");
    }
    pub fn s211_exit(&mut self) {
        self.say("s211-EXIT");
    }
    pub fn s_init(&mut self) {
        self.say("s-INIT");
    }
    pub fn s1_init(&mut self) {
        self.say("s1-INIT");
    }
    pub fn s2_init(&mut self) {
        self.say("s2-INIT");
    }
    pub fn s21_init(&mut self) {
        self.say("s21-INIT");
    }
    pub fn s_e(&mut self, _ev: &Ev) {
        self.say("s-E");
    }
    pub fn terminate(&mut self, _ev: &Ev) {
        self.say("terminate");
    }
    pub fn s1_i(&mut self, _ev: &Ev) {
        self.say("s1-I");
    }
    pub fn s1_a(&mut self, _ev: &Ev) {
        self.say("s1-A");
    }
    pub fn s1_b(&mut self, _ev: &Ev) {
        self.say("s1-B");
    }
    pub fn s1_f(&mut self, _ev: &Ev) {
        self.say("s1-F");
    }
    pub fn s1_c(&mut self, _ev: &Ev) {
        self.say("s1-C");
    }
    pub fn s11_h(&mut self, _ev: &Ev) {
        self.say("s11-H");
    }
    pub fn s11_g(&mut self, _ev: &Ev) {
        self.say("s11-G");
    }
    pub fn s2_f(&mut self, _ev: &Ev) {
        self.say("s2-F");
    }
    pub fn s2_c(&mut self, _ev: &Ev) {
        self.say("s2-C");
    }
    pub fn s21_g(&mut self, _ev: &Ev) {
        self.say("s21-G");
    }
    pub fn s21_a(&mut self, _ev: &Ev) {
        self.say("s21-A");
    }
    pub fn s21_b(&mut self, _ev: &Ev) {
        self.say("s21-B");
    }
    pub fn s211_h(&mut self, _ev: &Ev) {
        self.say("s211-H");
    }
    pub fn s211_d(&mut self, _ev: &Ev) {
        self.say("s211-D");
    }
    pub fn foo(&self, _ev: &Ev) -> bool {
        self.foo
    }
    pub fn no_foo(&self, _ev: &Ev) -> bool {
        !self.foo
    }
    pub fn s_i(&mut self, _ev: &Ev) {
        self.foo = false;
        self.say("s-I");
    }
    pub fn s1_d(&mut self, _ev: &Ev) {
        self.foo = true;
        self.say("s1-D");
    }
    pub fn s11_d(&mut self, _ev: &Ev) {
        self.foo = false;
        self.say("s11-D");
    }
    pub fn s2_i(&mut self, _ev: &Ev) {
        self.foo = true;
        self.say("s2-I");
    }
}

statechart! {
    machine QHsmTst, context Tst, event Ev, signal Sig;
    initial -> s2 / top_init;
    state s {
        entry / s_entry;
        exit / s_exit;
        initial -> s11 / s_init;
        I {
            [foo] / s_i;
            [else] pass;
        }
        E -> s11 / s_e;
        TERMINATE / terminate;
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
            [foo] -> s1 / s11_d;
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
