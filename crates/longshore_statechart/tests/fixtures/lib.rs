// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the fixtures share: three signals, an event, and a context with a
//! method of every kind a chart may name, and of the kinds it may not.

pub use longshore_statechart::statechart;
use longshore_statechart::{signals, Event};

signals! {
    /// The fixtures' signals.
    pub enum Sig { A, B, C }
}

/// An event that is its signal.
pub struct Ev(pub Sig);

impl Event for Ev {
    type Signal = Sig;
    fn signal(&self) -> Sig {
        self.0
    }
}

/// The fixtures' context.
pub struct Cx;

impl Cx {
    /// An action of a transition.
    pub fn act(&mut self, _ev: &Ev) {}
    /// An action of an entry, an exit or an initial transition.
    pub fn edge(&mut self) {}
    /// A guard.
    pub fn ok(&self, _ev: &Ev) -> bool {
        true
    }
    /// Another guard.
    pub fn no(&self, _ev: &Ev) -> bool {
        false
    }
    /// No guard: its result is no `bool`.
    pub fn number(&self, _ev: &Ev) -> u32 {
        0
    }
    /// No guard: it changes the context.
    pub fn hungry(&mut self, _ev: &Ev) -> bool {
        true
    }
    /// A guard named by one of the notation's words.
    pub fn pass(&self, _ev: &Ev) -> bool {
        true
    }
    /// An action of a transition named by one of the notation's words.
    pub fn shallow(&mut self, _ev: &Ev) {}
    /// An action of an entry named by one of the notation's words.
    pub fn exit(&mut self) {}
}
