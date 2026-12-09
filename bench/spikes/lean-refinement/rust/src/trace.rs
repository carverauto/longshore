// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The abstraction from the Rust state to the Lean model's, and one step as
//! a line of the trace the Lean replay checks.
//!
//! A line is whitespace-separated: the leaf and the abstract state before,
//! the event, the label of the branch the dispatch took (`state.SIGNAL` or
//! `state.SIGNAL[guard]`, as `GRAPH.label` prints it; `-` if no state handled
//! the signal), and the leaf and the abstract state after. Labels, not row
//! numbers, so the Lean chart and the generated Rust need agree only on names.

use crate::chart::{Primary, GRAPH};
use crate::primary::{Core, Ev};
use longshore_statechart::{Signal, Tran};

/// The model's state, as the Lean `Model.S` holds it: what the protocol
/// decides on, and nothing the implementation keeps for itself (`bug`).
pub fn abstract_state(core: &Core) -> [u64; 7] {
    [
        core.prepared,
        core.own_flushed,
        core.acked[0],
        core.acked[1],
        core.flushed[0],
        core.flushed[1],
        core.committed,
    ]
}

fn push_state(out: &mut String, leaf: Primary, core: &Core) {
    out.push_str(&(leaf.leaf() as u8).to_string());
    for v in abstract_state(core) {
        out.push(' ');
        out.push_str(&v.to_string());
    }
}

/// One step as a trace line.
pub fn line(
    before: (Primary, &Core),
    ev: &Ev,
    taken: Option<Tran>,
    after: (Primary, &Core),
) -> String {
    let mut out = String::new();
    push_state(&mut out, before.0, before.1);
    out.push_str(&format!(
        " {} {} {} {} {} ",
        ev.sig.index(),
        ev.who,
        ev.op,
        ev.flushed,
        ev.reachable
    ));
    match taken {
        Some(t) => out.push_str(&GRAPH.label(t).to_string()),
        None => out.push('-'),
    }
    out.push(' ');
    push_state(&mut out, after.0, after.1);
    out
}
