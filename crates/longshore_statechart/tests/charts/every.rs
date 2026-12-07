// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A machine with every kind of row: `s` holds `s1` (with `s11`, `s12`)
//! and `s2` (with `s21`), with shallow history in `s1` and deep history in
//! `s`; `t` stands alone. Its context records what ran, in order.

use longshore_statechart::{signals, statechart, Event};

signals! {
    /// The machine's signals.
    pub enum Sig { A, B, C, D, E, F, G, H, I, J, K }
}

/// An event: a signal, and whether guards hold.
#[derive(Clone, Copy, Debug)]
pub struct Ev(pub Sig, pub bool);

impl Event for Ev {
    type Signal = Sig;
    fn signal(&self) -> Sig {
        self.0
    }
}

/// The context: what ran, in order.
#[derive(Default, Debug)]
pub struct Core {
    /// The actions run.
    pub ran: Vec<&'static str>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "a machine hands its guards and actions the event by reference"
)]
impl Core {
    fn say(&mut self, what: &'static str) {
        self.ran.push(what);
    }
    fn begin(&mut self) {
        self.say("begin");
    }
    fn s_in(&mut self) {
        self.say("s_in");
    }
    fn s_out(&mut self) {
        self.say("s_out");
    }
    fn s_init(&mut self) {
        self.say("s_init");
    }
    fn s1_in(&mut self) {
        self.say("s1_in");
    }
    fn s1_out(&mut self) {
        self.say("s1_out");
    }
    fn s11_in(&mut self) {
        self.say("s11_in");
    }
    fn s11_out(&mut self) {
        self.say("s11_out");
    }
    fn s12_in(&mut self) {
        self.say("s12_in");
    }
    fn s12_out(&mut self) {
        self.say("s12_out");
    }
    fn s2_in(&mut self) {
        self.say("s2_in");
    }
    fn s2_out(&mut self) {
        self.say("s2_out");
    }
    fn s21_in(&mut self) {
        self.say("s21_in");
    }
    fn s21_out(&mut self) {
        self.say("s21_out");
    }
    fn t_in(&mut self) {
        self.say("t_in");
    }
    fn t_out(&mut self) {
        self.say("t_out");
    }
    fn act(&mut self, _: &Ev) {
        self.say("act");
    }
    fn first(&mut self, _: &Ev) {
        self.say("first");
    }
    fn holds(&self, ev: &Ev) -> bool {
        ev.1
    }
    fn never(&self, _: &Ev) -> bool {
        false
    }
}

statechart! {
    machine Every, context Core, event Ev, signal Sig;
    initial -> s / begin;

    state s {
        entry / s_in;
        exit / s_out;
        initial -> s11 / s_init;
        history deep -> s21;
        // To a state above the source's own leaf: nothing of `s` is
        // exited or entered.
        E -> t / act;
        K / act;
    }
    state s1 : s {
        entry / s1_in;
        exit / s1_out;
        initial -> s11;
        history shallow -> s12;
        // To itself.
        A -> s1 / act;
        // To a state below it.
        B -> s12 / act;
        // To the state above it.
        C -> s / act;
        // To a sibling's substate.
        D -> s21 / act;
    }
    state s11 : s1 {
        entry / s11_in;
        exit / s11_out;
        F / first {
            [never] -> t;
            [holds] {
                [never];
                [else] -> s12 / act;
            }
            [else];
        }
        G;
        H { [never] pass; [holds] / act; [else] pass; }
    }
    state s12 : s1 {
        entry / s12_in;
        exit / s12_out;
        I -> s11;
    }
    state s2 : s {
        entry / s2_in;
        exit / s2_out;
        initial -> s21;
    }
    state s21 : s2 {
        entry / s21_in;
        exit / s21_out;
        F / act;
    }
    state t {
        entry / t_in;
        exit / t_out;
        // Into the histories.
        I -> s1 history;
        J -> s history / act;
    }
}
