// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Dispatch through `statechart!` against the same machine written by
//! hand (`add-statechart`, task 4.2). The machine is `QHsmTst`, the one
//! made to take every topology of a transition, three ways:
//!
//! - `declared`: by `statechart!`;
//! - `by_hand`: in the shape the macro expands to, a `match` a state
//!   that falls through to its parent, with the exits and entries of a
//!   transition walked along the parents;
//! - `flat`: one `match` on the leaf and the signal, with each
//!   transition's actions written out. It is reported, not held to: no
//!   one would keep it up by hand.
//!
//! Every action folds its number into a sum, so the three must end in
//! the same sum and the same leaf, which is checked before anything is
//! measured. Counting (`longshore_statechart`'s feature `cover`) must be
//! off when measuring: one build of this bench together with a crate's
//! tests would turn it on.
//!
//!   cargo bench -p longshore-bench --bench statechart

mod by_hand;
mod declared;
mod flat;

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use std::hint::black_box;

/// The machine's signals.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Signal {
    /// To the state itself.
    A,
    /// To a substate.
    B,
    /// To a sibling's side.
    C,
    /// By the variable.
    D,
    /// From the outermost state.
    E,
    /// Across, two levels down.
    F,
    /// Across, from the leaf.
    G,
    /// To the outermost state.
    H,
    /// Internal, by the variable.
    I,
}

/// What each action folds into the sum.
pub(crate) mod code {
    pub const S_ENTRY: u64 = 1;
    pub const S_EXIT: u64 = 2;
    pub const S1_ENTRY: u64 = 3;
    pub const S1_EXIT: u64 = 4;
    pub const S11_ENTRY: u64 = 5;
    pub const S11_EXIT: u64 = 6;
    pub const S2_ENTRY: u64 = 7;
    pub const S2_EXIT: u64 = 8;
    pub const S21_ENTRY: u64 = 9;
    pub const S21_EXIT: u64 = 10;
    pub const S211_ENTRY: u64 = 11;
    pub const S211_EXIT: u64 = 12;
    pub const TOP_INIT: u64 = 13;
    pub const S_INIT: u64 = 14;
    pub const S1_INIT: u64 = 15;
    pub const S2_INIT: u64 = 16;
    pub const S21_INIT: u64 = 17;
    pub const S_E: u64 = 18;
    pub const S_I: u64 = 19;
    pub const S1_I: u64 = 20;
    pub const S1_D: u64 = 21;
    pub const S1_A: u64 = 22;
    pub const S1_B: u64 = 23;
    pub const S1_F: u64 = 24;
    pub const S1_C: u64 = 25;
    pub const S11_H: u64 = 26;
    pub const S11_D: u64 = 27;
    pub const S11_G: u64 = 28;
    pub const S2_I: u64 = 29;
    pub const S2_F: u64 = 30;
    pub const S2_C: u64 = 31;
    pub const S21_G: u64 = 32;
    pub const S21_A: u64 = 33;
    pub const S21_B: u64 = 34;
    pub const S211_H: u64 = 35;
    pub const S211_D: u64 = 36;
}

/// The machine's variable, and the sum of what its actions did.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Tally {
    /// `QHsmTst`'s `foo`.
    pub(crate) foo: bool,
    /// Every action's number, folded in order.
    pub(crate) sum: u64,
}

impl Tally {
    /// Fold the action of number `code` into the sum.
    #[inline]
    pub(crate) fn note(&mut self, code: u64) {
        self.sum = self.sum.wrapping_mul(31).wrapping_add(code);
    }
}

/// Events to dispatch: every signal, in an order that is not a pattern.
fn events() -> Vec<Signal> {
    const ALL: [Signal; 9] = [
        Signal::A,
        Signal::B,
        Signal::C,
        Signal::D,
        Signal::E,
        Signal::F,
        Signal::G,
        Signal::H,
        Signal::I,
    ];
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    (0..4096)
        .map(|_| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ALL[(seed >> 33) as usize % ALL.len()]
        })
        .collect()
}

fn bench(c: &mut Criterion) {
    let events = events();
    // The three are one machine: the same actions in the same order, and
    // the same leaf, after every event.
    let (mut one, mut two, mut three) = (Tally::default(), Tally::default(), Tally::default());
    let mut declared = declared::start(&mut one);
    let mut by_hand = by_hand::ByHand::start(&mut two);
    let mut flat = flat::Flat::start(&mut three);
    for (at, &signal) in events.iter().enumerate() {
        declared::dispatch(&mut declared, &mut one, signal);
        by_hand.dispatch(&mut two, signal);
        flat.dispatch(&mut three, signal);
        assert_eq!(one, two, "event {at}, {signal:?}: by hand");
        assert_eq!(one, three, "event {at}, {signal:?}: flat");
        assert_eq!(declared::in_s211(declared), by_hand.in_s211());
        assert_eq!(declared::in_s211(declared), flat.in_s211());
    }
    // Counting is off when measuring; a test run only runs each once.
    if longshore_statechart::COVER_ON && std::env::args().any(|arg| arg == "--bench") {
        eprintln!("statechart: longshore_statechart is built with `cover`: build this bench alone");
        std::process::exit(1);
    }
    let mut g = c.benchmark_group("statechart");
    let _: &mut _ = g.throughput(Throughput::Elements(events.len() as u64));
    let _: &mut _ = g.bench_function("declared", |b| {
        b.iter(|| {
            let mut tally = Tally::default();
            let mut m = declared::start(&mut tally);
            for &signal in &events {
                declared::dispatch(&mut m, &mut tally, black_box(signal));
            }
            black_box(tally.sum)
        });
    });
    let _: &mut _ = g.bench_function("by_hand", |b| {
        b.iter(|| {
            let mut tally = Tally::default();
            let mut m = by_hand::ByHand::start(&mut tally);
            for &signal in &events {
                m.dispatch(&mut tally, black_box(signal));
            }
            black_box(tally.sum)
        });
    });
    let _: &mut _ = g.bench_function("flat", |b| {
        b.iter(|| {
            let mut tally = Tally::default();
            let mut m = flat::Flat::start(&mut tally);
            for &signal in &events {
                m.dispatch(&mut tally, black_box(signal));
            }
            black_box(tally.sum)
        });
    });
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
