// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A branch nested sixteen deep in choices.

use chart_fixtures::{statechart, Cx, Ev, Sig};

statechart! {
    machine M, context Cx, event Ev, signal Sig;
    initial -> a;
    state a { A { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] { [ok] -> a; [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } [else]; } }
}

fn main() {}
