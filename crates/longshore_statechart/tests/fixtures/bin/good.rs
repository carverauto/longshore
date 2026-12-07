// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A chart that keeps every rule: it compiles.

use chart_fixtures::{statechart, Cx, Ev, Sig};

statechart! {
    machine M, context Cx, event Ev, signal Sig;
    initial -> s / edge;
    state s {
        entry / edge;
        exit / edge;
        initial -> s1;
        history deep -> s2;
        A -> t;
        B / act;
    }
    state s1: s {
        A, C { [ok] -> s2 / act; [no] pass; [else] { [ok] / act; [else]; } }
    }
    state s2: s {
        C -> s1 / act;
    }
    state t {
        A -> s history;
        B;
    }
}

fn main() {}
