// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A state sixteen levels below a top state.

use chart_fixtures::{statechart, Cx, Ev, Sig};

statechart! {
    machine M, context Cx, event Ev, signal Sig;
    initial -> l00;
    state l00 { initial -> l01; }
    state l01: l00 { initial -> l02; }
    state l02: l01 { initial -> l03; }
    state l03: l02 { initial -> l04; }
    state l04: l03 { initial -> l05; }
    state l05: l04 { initial -> l06; }
    state l06: l05 { initial -> l07; }
    state l07: l06 { initial -> l08; }
    state l08: l07 { initial -> l09; }
    state l09: l08 { initial -> l10; }
    state l10: l09 { initial -> l11; }
    state l11: l10 { initial -> l12; }
    state l12: l11 { initial -> l13; }
    state l13: l12 { initial -> l14; }
    state l14: l13 { initial -> l15; }
    state l15: l14 { initial -> l16; }
    state l16: l15 { A; }
}

fn main() {}
