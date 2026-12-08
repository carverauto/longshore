// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The toaster oven of the paper (M. Samek, "State Machine Modeling for
//! the AI Era: The Linear Statechart Notation", 2026, Fig. 1 and 3).
//!
//! Transcribed from `models/toaster.qmodel` of the notation's reference
//! implementation, <https://github.com/QuantumLeaps/ai-statechart>
//! (Copyright (c) 2026 Quantum Leaps, LLC; MIT License): its states,
//! transitions and their order, with a method named for what each action
//! and guard does in place of its code in C. The model's license, its
//! notice as it stands there, is `tests/LICENSE-ai-statechart`; it covers
//! this transcription and the machine's snapshots in `tests/model/`, its
//! drawings and its QModel export.

use longshore_statechart::{signals, statechart, Event};

signals! {
    /// The oven's signals.
    pub enum Sig { OPEN, CLOSE, TOAST, BAKE, OFF }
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

/// The oven: what it printed, in order.
#[derive(Debug, Default)]
pub struct Oven {
    /// What was printed.
    pub out: Vec<&'static str>,
}

impl Oven {
    fn say(&mut self, what: &'static str) {
        if !what.is_empty() {
            self.out.push(what);
        }
    }
    pub fn door_closed(&mut self) {
        self.say("door-Closed");
    }
    pub fn nothing(&mut self) {
        self.say("");
    }
    pub fn heater_on(&mut self) {
        self.say("heater-On");
    }
    pub fn heater_off(&mut self) {
        self.say("heater-Off");
    }
    pub fn heating_init(&mut self) {
        self.say("heating-init");
    }
    pub fn toasting(&mut self) {
        self.say("toasting");
    }
    pub fn baking(&mut self) {
        self.say("baking");
    }
    pub fn toaster_off(&mut self) {
        self.say("toaster-Off");
    }
    pub fn door_open_lamp_on(&mut self) {
        self.say("door-Open,lamp-On");
    }
    pub fn lamp_off(&mut self) {
        self.say("lamp-Off");
    }
}

statechart! {
    machine Toaster, context Oven, event Ev, signal Sig;
    initial -> doorClosed;
    state doorClosed {
        entry / door_closed;
        // The model's exit action is there, and empty.
        exit / nothing;
        initial -> off;
        history shallow -> off;
        OPEN -> doorOpen;
        TOAST -> toasting;
        BAKE -> baking;
        OFF -> off;
    }
    state heating : doorClosed {
        entry / heater_on;
        exit / heater_off;
        initial -> toasting / heating_init;
    }
    state toasting : heating {
        entry / toasting;
    }
    state baking : heating {
        entry / baking;
    }
    state off : doorClosed {
        entry / toaster_off;
    }
    state doorOpen {
        entry / door_open_lamp_on;
        exit / lamp_off;
        CLOSE -> doorClosed history;
    }
}
