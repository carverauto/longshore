// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A branch into the history of a state that declares none.

use chart_fixtures::{statechart, Cx, Ev, Sig};

statechart! {
    machine M, context Cx, event Ev, signal Sig;
    initial -> a;
    state a { initial -> b; }
    state b: a { A -> c; }
    state c { A { [ok] -> a history; [else]; } }
}

fn main() {}
