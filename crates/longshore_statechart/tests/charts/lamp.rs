// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A lamp over a context that is generic: it starts `off`, and `on`
//! remembers whether it was `dim` or `bright`, with `bright` its default.

use longshore_statechart::{signals, statechart, Event};

signals! {
    /// The lamp's signals.
    pub enum Sig { Switch, Turn, Tap }
}

/// A switch pressed, or the dial turned.
#[derive(Clone, Copy, Debug)]
pub struct Ev(pub Sig);

impl Event for Ev {
    type Signal = Sig;
    fn signal(&self) -> Sig {
        self.0
    }
}

/// Where the lamp writes what it does.
pub trait Sink {
    /// One thing done.
    fn put(&mut self, what: &'static str);
}

impl Sink for Vec<&'static str> {
    fn put(&mut self, what: &'static str) {
        self.push(what);
    }
}

/// The lamp's context: a sink of its user's.
#[derive(Debug, Default)]
pub struct Lamp<S> {
    /// What the lamp did.
    pub log: S,
}

impl<S: Sink> Lamp<S> {
    pub fn lit(&mut self) {
        self.log.put("lit");
    }
    pub fn dark(&mut self) {
        self.log.put("dark");
    }
    pub fn dimmed(&mut self) {
        self.log.put("dimmed");
    }
    pub fn full(&mut self) {
        self.log.put("full");
    }
}

statechart! {
    machine Light, context Lamp<S>, event Ev, signal Sig;
    generics [S: Sink];
    initial -> off;

    state off {
        Switch -> on history;
    }
    state on {
        entry / lit;
        exit / dark;
        initial -> dim;
        history shallow -> bright;
        Switch -> off;
    }
    state dim : on {
        entry / dimmed;
        Turn -> bright;
    }
    state bright : on {
        entry / full;
        // One row, either signal.
        Turn, Tap -> dim;
    }
}
