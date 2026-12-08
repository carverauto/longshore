// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The PELICAN crossing (a pedestrian light controlled crossing) of the
//! QP framework's examples, the paper's Fig. 4: cars have green until a
//! pedestrian waits and the least green time is over; then pedestrians
//! walk, then their light flashes.
//!
//! Transcribed from `models/pelican.qmodel` of the notation's reference
//! implementation, <https://github.com/QuantumLeaps/ai-statechart>
//! (Copyright (c) 2026 Quantum Leaps, LLC; MIT License): its states,
//! transitions and their order, with a method named for what each action
//! and guard does in place of its code in C. The model's license, its
//! notice as it stands there, is `tests/LICENSE-ai-statechart`; it covers
//! this transcription and the machine's snapshots in `tests/model/`, its
//! drawings and its QModel export.

use longshore_statechart::{signals, statechart, Event};

/// How often the pedestrians' light flashes.
pub const FLASHES: u8 = 2;

signals! {
    /// The crossing's signals.
    pub enum Sig { PEDS_WAITING, TIMEOUT, OFF, ON }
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

/// The crossing: its count of flashes, and what it showed, in order.
#[derive(Debug, Default)]
pub struct Crossing {
    /// The flashes left, twice over, and whether the light is on.
    pub flashes: u8,
    /// What was shown.
    pub out: Vec<&'static str>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "a machine hands its guards and actions the event by reference"
)]
impl Crossing {
    fn say(&mut self, what: &'static str) {
        self.out.push(what);
    }
    pub fn subscribe(&mut self) {
        self.say("subscribe");
    }
    pub fn cars_red_peds_dont_walk(&mut self) {
        self.say("cars RED, peds DONT_WALK");
    }
    pub fn cars_red(&mut self) {
        self.say("cars RED");
    }
    pub fn cars_green(&mut self) {
        self.say("cars GREEN");
    }
    pub fn disarm(&mut self) {
        self.say("disarm");
    }
    pub fn no_ped(&mut self) {
        self.say("carsGreenNoPed");
    }
    pub fn interruptible(&mut self) {
        self.say("carsGreenInt");
    }
    pub fn ped_wait(&mut self) {
        self.say("carsGreenPedWait");
    }
    pub fn cars_yellow(&mut self) {
        self.say("cars YELLOW");
    }
    pub fn peds_dont_walk(&mut self) {
        self.say("peds DONT_WALK");
    }
    pub fn peds_walk(&mut self) {
        self.say("peds WALK");
    }
    pub fn offline(&mut self) {
        self.say("offline");
    }
    pub fn start_flashing(&mut self) {
        self.flashes = FLASHES * 2 + 1;
        self.say("pedsFlash");
    }
    pub fn more(&self, _ev: &Ev) -> bool {
        self.flashes != 0
    }
    pub fn count_down(&mut self, _ev: &Ev) {
        self.flashes -= 1;
    }
    pub fn on(&self, _ev: &Ev) -> bool {
        self.flashes & 1 == 0
    }
    pub fn dont_walk(&mut self, _ev: &Ev) {
        self.say("peds DONT_WALK");
    }
    pub fn blank(&mut self, _ev: &Ev) {
        self.say("peds BLANK");
    }
    pub fn flash(&mut self, _ev: &Ev) {
        self.flashes ^= 1;
        self.say(if self.flashes & 1 == 0 {
            "cars RED, peds DONT_WALK"
        } else {
            "cars BLANK, peds BLANK"
        });
    }
}

statechart! {
    machine Pelican, context Crossing, event Ev, signal Sig;
    initial -> operational / subscribe;
    state operational {
        entry / cars_red_peds_dont_walk;
        initial -> carsEnabled;
        history deep -> carsEnabled;
        OFF -> offline;
    }
    state carsEnabled : operational {
        exit / cars_red;
        initial -> carsGreen;
    }
    state carsGreen : carsEnabled {
        entry / cars_green;
        exit / disarm;
        initial -> carsGreenNoPed;
    }
    state carsGreenNoPed : carsGreen {
        entry / no_ped;
        PEDS_WAITING -> carsGreenPedWait;
        TIMEOUT -> carsGreenInt;
    }
    state carsGreenInt : carsGreen {
        entry / interruptible;
        PEDS_WAITING -> carsYellow;
    }
    state carsGreenPedWait : carsGreen {
        entry / ped_wait;
        TIMEOUT -> carsYellow;
    }
    state carsYellow : carsEnabled {
        entry / cars_yellow;
        exit / disarm;
        TIMEOUT -> pedsEnabled;
    }
    state pedsEnabled : operational {
        exit / peds_dont_walk;
        initial -> pedsWalk;
    }
    state pedsWalk : pedsEnabled {
        entry / peds_walk;
        exit / disarm;
        TIMEOUT -> pedsFlash;
    }
    state pedsFlash : pedsEnabled {
        entry / start_flashing;
        exit / disarm;
        TIMEOUT {
            [more] / count_down {
                [on] / dont_walk;
                [else] / blank;
            }
            [else] -> carsEnabled;
        }
    }
    state offline {
        entry / offline;
        exit / disarm;
        TIMEOUT / flash;
        ON -> operational history;
    }
}
