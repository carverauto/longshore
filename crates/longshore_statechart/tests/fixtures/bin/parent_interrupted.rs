// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A state declared after a state that is not below its parent.

use chart_fixtures::{statechart, Cx, Ev, Sig};

statechart! {
    machine M, context Cx, event Ev, signal Sig;
    initial -> a;
    state a { initial -> b; A -> c; }
    state b: a { A; }
    state c { A -> d; }
    state d: a { A; }
}

fn main() {}
