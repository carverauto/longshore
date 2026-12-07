// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A state that only its parent's initial transition leads to, the parent
//! entered only on the way to another of its substates.

use chart_fixtures::{statechart, Cx, Ev, Sig};

statechart! {
    machine M, context Cx, event Ev, signal Sig;
    initial -> a1;
    state a { initial -> a2; }
    state a1 : a { A; }
    state a2 : a { A; }
}

fn main() {}
