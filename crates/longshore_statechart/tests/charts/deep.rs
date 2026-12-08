// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A machine at the notation's limits: sixteen states one in another, the
//! last fifteen levels below the first, and in it a branch nested fifteen
//! deep in choices. Its context counts the states that are active.

use longshore_statechart::{signals, statechart, Event};

signals! {
    /// The machine's signals.
    pub enum Sig { A, B, C, D }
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

/// How many states are active, how many were entered in all, and how
/// often the innermost branch was taken.
#[derive(Debug, Default)]
pub struct Depth {
    /// The states entered and not exited.
    pub active: u32,
    /// The states entered, ever.
    pub entered: u32,
    /// Times the innermost branch was taken.
    pub counted: u32,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "a machine hands its guards and actions the event by reference"
)]
impl Depth {
    pub fn down(&mut self) {
        self.active += 1;
        self.entered += 1;
    }
    pub fn up(&mut self) {
        self.active -= 1;
    }
    pub fn ok(&self, _ev: &Ev) -> bool {
        true
    }
    pub fn count(&mut self, _ev: &Ev) {
        self.counted += 1;
    }
}

statechart! {
    machine Deep, context Depth, event Ev, signal Sig;
    initial -> l00;
    state l00 {
        entry / down;
        exit / up;
        initial -> l01;
        history deep -> l15;
        C -> out;
    }
    state l01 : l00 {
        entry / down;
        exit / up;
        initial -> l02;
    }
    state l02 : l01 {
        entry / down;
        exit / up;
        initial -> l03;
    }
    state l03 : l02 {
        entry / down;
        exit / up;
        initial -> l04;
    }
    state l04 : l03 {
        entry / down;
        exit / up;
        initial -> l05;
    }
    state l05 : l04 {
        entry / down;
        exit / up;
        initial -> l06;
    }
    state l06 : l05 {
        entry / down;
        exit / up;
        initial -> l07;
    }
    state l07 : l06 {
        entry / down;
        exit / up;
        initial -> l08;
    }
    state l08 : l07 {
        entry / down;
        exit / up;
        initial -> l09;
    }
    state l09 : l08 {
        entry / down;
        exit / up;
        initial -> l10;
    }
    state l10 : l09 {
        entry / down;
        exit / up;
        initial -> l11;
    }
    state l11 : l10 {
        entry / down;
        exit / up;
        initial -> l12;
    }
    state l12 : l11 {
        entry / down;
        exit / up;
        initial -> l13;
    }
    state l13 : l12 {
        entry / down;
        exit / up;
        initial -> l14;
    }
    state l14 : l13 {
        entry / down;
        exit / up;
        initial -> l15;
    }
    state l15 : l14 {
        entry / down;
        exit / up;
        A -> l00;
        B { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] / count; [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; }
    }
    state out {
        C -> l00 history;
        // Into the deepest state at once: sixteen entered by one path.
        D -> l15;
    }
}
