// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Hierarchical state machines declared once, in Rust.
//!
//! [`statechart!`] takes a declaration in which each line states one fact
//! and gives the machine's dispatch as static `match`es, a constant
//! [`Graph`] of its rows, counters of what a run took ([`Cover`]), and,
//! with the feature `draw`, its drawing as text in the Linear Statechart
//! Notation. The contract it keeps is in
//! `openspec/changes/archive/2026-12-08-add-statechart/design.md` ("The contract").

mod check;
mod counts;
mod cover;
#[cfg(feature = "draw")]
mod coverage;
#[cfg(feature = "draw")]
mod draw;
#[cfg(feature = "draw")]
mod draw_plan;
mod find;
mod graph;
mod macro_arms;
mod macro_edges;
mod macro_rows;
mod macros;
#[cfg(feature = "draw")]
mod qmodel;
mod rules;
mod run;
mod tables;

pub use check::{LEVELS_MOST, STATES_MOST};
pub use counts::{Counts, Unhandled};
pub use cover::{Cover, COVER_ON};
#[cfg(feature = "draw")]
pub use coverage::Coverage;
#[cfg(feature = "draw")]
pub use draw::{check_drawing, draw, View};
pub use find::Label;
pub use graph::{Graph, Kind, Memory, Outcome, Row, NO_ROW};
#[cfg(feature = "draw")]
pub use qmodel::to_qmodel;
pub use run::{start, transit, Hooks, Step};
pub use tables::{Tables, NO_STATE};

/// The signals of a machine: an enum of its user's.
pub trait Signal: Copy {
    /// How many signals there are.
    const COUNT: usize;
    /// The signal's index, below [`Signal::COUNT`].
    fn index(self) -> usize;
    /// The name of the signal of index `index`.
    fn name(index: usize) -> &'static str;
}

/// An event of a machine: it gives its signal.
pub trait Event {
    /// The machine's signals.
    type Signal: Signal;
    /// The event's signal.
    fn signal(&self) -> Self::Signal;
}

/// The identity of a transition or of a branch: the index of its row in
/// its machine's graph.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Tran(u16);

impl Tran {
    /// The identity of row `row`.
    #[must_use]
    pub const fn at(row: u16) -> Tran {
        Tran(row)
    }

    /// The row.
    #[must_use]
    pub const fn row(self) -> u16 {
        self.0
    }
}
