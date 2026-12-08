// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The order of a machine's actions for every relation of a transition's
//! source and target, its choices, `pass`, and its histories (contract S1).

use super::chart::{Core, Ev, Every, Sig, State, GRAPH, ROWS, STATES};
use longshore_statechart::{Kind, Tran};

/// A machine started, and its context with what starting ran dropped.
fn started() -> (Every, Core) {
    let mut cx = Core::default();
    let m = Every::start(&mut cx);
    cx.ran.clear();
    (m, cx)
}

/// Dispatch `sig` with guards that hold or not: what ran.
fn ran(m: &mut Every, cx: &mut Core, sig: Sig, holds: bool) -> Vec<&'static str> {
    cx.ran.clear();
    let _: Option<Tran> = m.dispatch(cx, &Ev(sig, holds));
    cx.ran.clone()
}

#[test]
fn the_graph_has_the_declarations_rows_in_order() {
    assert_eq!(STATES, 7);
    assert_eq!(GRAPH.rows().len(), ROWS);
    let states: Vec<&str> = GRAPH
        .rows()
        .iter()
        .filter(|r| r.kind == Kind::State)
        .map(|r| r.name)
        .collect();
    assert_eq!(states, ["s", "s1", "s11", "s12", "s2", "s21", "t"]);
    assert_eq!(GRAPH.rows()[0].kind, Kind::Initial);
    assert!(GRAPH.seek("s11", "F", &["holds", "else"]).is_some());
    assert_eq!(GRAPH.seek("s11", "F", &["holds", "missing"]), None);
    assert_eq!(GRAPH.seek("s", "F", &[]), None);
    assert_eq!(GRAPH.state("s").row(), 1);
    assert_eq!(GRAPH.initial("").row(), 0);
}

#[test]
fn start_enters_from_the_outermost_state_down_to_a_leaf() {
    let mut cx = Core::default();
    let m = Every::start(&mut cx);
    assert_eq!(cx.ran, ["begin", "s_in", "s_init", "s1_in", "s11_in"]);
    assert_eq!(m.leaf(), State::s11);
}

#[test]
fn exits_then_the_action_then_entries_for_every_relation() {
    let (mut m, mut cx) = started();
    // To the source itself: it is exited and entered.
    let itself = ["s11_out", "s1_out", "act", "s1_in", "s11_in"];
    assert_eq!(ran(&mut m, &mut cx, Sig::A, true), itself);
    // To a state below the source: the source is not exited.
    assert_eq!(
        ran(&mut m, &mut cx, Sig::B, true),
        ["s11_out", "act", "s12_in"]
    );
    assert_eq!(m.leaf(), State::s12);
    // To a state above the source: it is neither exited nor entered, and
    // its initial transition is taken.
    let above = ["s12_out", "s1_out", "act", "s_init", "s1_in", "s11_in"];
    assert_eq!(ran(&mut m, &mut cx, Sig::C, true), above);
    // Elsewhere: up to the least common ancestor, and down.
    let elsewhere = ["s11_out", "s1_out", "act", "s2_in", "s21_in"];
    assert_eq!(ran(&mut m, &mut cx, Sig::D, true), elsewhere);
    assert_eq!(m.leaf(), State::s21);
    // Handled by a state above the leaf, to a top state.
    let top = ["s21_out", "s2_out", "s_out", "act", "t_in"];
    assert_eq!(ran(&mut m, &mut cx, Sig::E, true), top);
    assert_eq!(m.leaf(), State::t);
}

#[test]
fn a_transition_is_named_by_the_row_that_ended_it() {
    let (mut m, mut cx) = started();
    assert_eq!(
        m.dispatch(&mut cx, &Ev(Sig::A, true)),
        Some(GRAPH.find("s1", "A", &[]))
    );
    assert_eq!(
        m.dispatch(&mut cx, &Ev(Sig::G, true)),
        Some(GRAPH.find("s11", "G", &[]))
    );
    assert_eq!(
        m.dispatch(&mut cx, &Ev(Sig::K, true)),
        Some(GRAPH.find("s", "K", &[]))
    );
    let nested = Some(GRAPH.find("s11", "F", &["holds", "else"]));
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::F, true)), nested);
    assert_eq!(m.leaf(), State::s12);
}

#[test]
fn a_choice_takes_its_first_guard_that_holds_and_else_the_rest() {
    let (mut m, mut cx) = started();
    // No guard holds: the action before the choice ran, and `[else]`
    // handles the event with nothing more.
    assert_eq!(ran(&mut m, &mut cx, Sig::F, false), ["first"]);
    assert_eq!(m.leaf(), State::s11);
    // The action before the choice runs before its guards, and a choice
    // within a choice goes on in order.
    let nested = ["first", "s11_out", "act", "s12_in"];
    assert_eq!(ran(&mut m, &mut cx, Sig::F, true), nested);
    assert_eq!(m.leaf(), State::s12);
    assert_eq!(ran(&mut m, &mut cx, Sig::I, true), ["s12_out", "s11_in"]);
    // An internal transition with no action: handled, and nothing runs.
    assert!(ran(&mut m, &mut cx, Sig::G, true).is_empty());
    // Internal, with an action.
    assert_eq!(ran(&mut m, &mut cx, Sig::H, true), ["act"]);
    assert_eq!(m.leaf(), State::s11);
}

#[test]
fn a_passed_event_goes_to_the_parent_and_an_unhandled_one_nowhere() {
    let (mut m, mut cx) = started();
    // `H` is passed by `s11`; no state above names it.
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::H, false)), None);
    assert!(cx.ran.is_empty());
    // `K` is handled by `s`, two levels up, internally.
    assert_eq!(ran(&mut m, &mut cx, Sig::K, true), ["act"]);
    assert_eq!(m.leaf(), State::s11);
    // `J` is named by no state on the way up.
    assert_eq!(m.dispatch(&mut cx, &Ev(Sig::J, true)), None);
    // `F` in `s21` is its own, not the choice of `s11`.
    assert_eq!(ran(&mut m, &mut cx, Sig::D, true).last(), Some(&"s21_in"));
    assert_eq!(ran(&mut m, &mut cx, Sig::F, true), ["act"]);
}

#[test]
fn a_history_remembers_from_the_moment_a_substate_is_entered() {
    let (mut m, mut cx) = started();
    // Out of `s` straight from where the machine started: `s1` remembers
    // `s11`, which is not its history's default.
    assert_eq!(ran(&mut m, &mut cx, Sig::E, true).last(), Some(&"t_in"));
    assert_eq!(
        ran(&mut m, &mut cx, Sig::I, true),
        ["t_out", "s_in", "s1_in", "s11_in"]
    );
    assert_eq!(m.leaf(), State::s11);
}

#[test]
fn a_history_takes_what_it_remembers() {
    let (mut m, mut cx) = started();
    assert_eq!(ran(&mut m, &mut cx, Sig::B, true).last(), Some(&"s12_in"));
    assert_eq!(ran(&mut m, &mut cx, Sig::E, true).last(), Some(&"t_in"));
    // Shallow: the substate of `s1` last entered.
    assert_eq!(
        ran(&mut m, &mut cx, Sig::I, true),
        ["t_out", "s_in", "s1_in", "s12_in"]
    );
    assert_eq!(ran(&mut m, &mut cx, Sig::D, true).last(), Some(&"s21_in"));
    assert_eq!(ran(&mut m, &mut cx, Sig::E, true).last(), Some(&"t_in"));
    // Deep: the leaf of `s` last entered, with the entries on the way,
    // and no initial action.
    let deep = ["t_out", "act", "s_in", "s2_in", "s21_in"];
    assert_eq!(ran(&mut m, &mut cx, Sig::J, true), deep);
    assert_eq!(m.leaf(), State::s21);
}

#[test]
fn a_history_into_an_active_state_takes_what_the_leaf_says() {
    let (mut m, mut cx) = started();
    assert_eq!(ran(&mut m, &mut cx, Sig::B, true).last(), Some(&"s12_in"));
    // From `s12` into the shallow history of `s1`, which is above it and
    // is not exited: `s12` is left, and entered again, since it is what
    // `s1` remembers; not `s11`, where its initial transition leads.
    assert_eq!(
        ran(&mut m, &mut cx, Sig::L, true),
        ["s12_out", "act", "s12_in"]
    );
    assert_eq!(m.leaf(), State::s12);
    assert_eq!(ran(&mut m, &mut cx, Sig::D, true).last(), Some(&"s21_in"));
    // From `s21` into the deep history of `s`, two levels above: the leaf
    // `s21`, not `s11`, where the initial transitions of `s` lead.
    assert_eq!(
        ran(&mut m, &mut cx, Sig::L, true),
        ["s21_out", "s2_out", "act", "s2_in", "s21_in"]
    );
    assert_eq!(m.leaf(), State::s21);
}

#[test]
fn a_row_has_a_label() {
    let label = |tran: Tran| GRAPH.label(tran).to_string();
    assert_eq!(
        label(GRAPH.find("s11", "F", &["holds", "else"])),
        "s11.F[holds][else]"
    );
    assert_eq!(label(GRAPH.find("s11", "F", &["never"])), "s11.F[never]");
    assert_eq!(label(GRAPH.find("s", "E", &[])), "s.E");
    assert_eq!(label(GRAPH.state("s21")), "s21");
    assert_eq!(label(GRAPH.initial("s1")), "s1.initial");
    assert_eq!(label(GRAPH.history("s")), "s.history");
    assert_eq!(label(GRAPH.initial("")), "initial");
}

#[test]
#[should_panic(expected = "state `s` has no such row for `F`")]
fn a_row_that_is_not_there_is_no_identity() {
    assert_eq!(GRAPH.find("s", "F", &[]).row(), 0);
}

#[test]
fn a_machine_is_a_small_value() {
    let mut cx = Core::default();
    let a = Every::start(&mut cx);
    let b = a;
    assert_eq!(a, b);
    assert_eq!(core::mem::size_of::<Every>(), 1 + STATES);
}
