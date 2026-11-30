// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The chooser: seeded, it draws as the simulator's numbers always have;
//! scripted, it takes its answers from a list, asks only what has more than
//! one answer, keeps to its fault budget, and says where the list ran out.

use longshore_common::io::{Completions, Limits};
use longshore_common::sim::choose::{Asked, Chooser, Decision, Fault, Kind, Script};
use longshore_common::sim::digest::digest_of;
use longshore_common::sim::prng::Prng;
use longshore_common::sim::scenario::echo;
use longshore_common::sim::{Faults, SimIo};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

const LIMITS: Limits = Limits::BASE
    .with_sockets_max(4)
    .with_buffers(3)
    .with_buffer_size(4096)
    .with_ops_max(4);
const ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 443);
/// Benign faults, so that every run ends with every byte echoed.
const BENIGN: Faults = Faults::NONE
    .with_short_send(300_000)
    .with_partial_recv(300_000)
    .with_delay(200_000)
    .with_reorder(100_000);

#[cfg(test)]
fn scripted(answers: &[u16], budget: u32) -> Chooser {
    Chooser::scripted(Script::new(answers, budget))
}

#[cfg(test)]
fn script(chooser: &Chooser) -> &Script {
    chooser.script().expect("a scripted chooser")
}

/// An echo of a few chunks on a simulator whose choices come from
/// `chooser`: its trace hash, and the chooser as the run left it.
#[cfg(test)]
fn echo_with(chooser: Chooser, faults: Faults) -> (u64, Chooser) {
    let mut io = SimIo::with_chooser(LIMITS, 1, faults, chooser);
    let mut out = Completions::new(8);
    let stats = echo(&mut io, ADDR, 20_000, 4096, false, &mut out).expect("the echo ends");
    assert!(stats.sends() > 0, "the echo sent nothing");
    (io.trace_hash(), io.chooser().clone())
}

/// The digest of the state an echo like [`echo_with`]'s ends in.
#[cfg(test)]
fn echo_digest(chooser: Chooser) -> u128 {
    let mut io = SimIo::with_chooser(LIMITS, 1, BENIGN, chooser);
    let mut out = Completions::new(8);
    let stats = echo(&mut io, ADDR, 20_000, 4096, false, &mut out).expect("the echo ends");
    assert!(stats.sends() > 0, "the echo sent nothing");
    digest_of(&io)
}

/// A list that answers every decision of an echo under `faults`, built by
/// running it again and again, each time answering the decision it stopped
/// at. Answers alternate between the last and the first, so faults fire
/// and are spared in turn.
#[cfg(test)]
fn full_list(faults: Faults, budget: u32) -> Vec<u16> {
    let mut list = Vec::new();
    for _ in 0..10_000 {
        let (_, chooser) = echo_with(scripted(&list, budget), faults);
        let Some(next) = script(&chooser).next() else {
            return list;
        };
        let last = next.answers() - 1;
        list.push(if list.len() % 2 == 0 { last } else { 0 });
    }
    panic!("an echo of 20,000 bytes asked more than 10,000 decisions");
}

#[test]
fn seeded_draws_as_the_simulator_always_has() {
    for seed in [0, 1, 7, 0x5eed] {
        let (mut chooser, mut rng) = (Chooser::seeded(seed), Prng::new(seed));
        for i in 0..2_000u64 {
            let rate = (i % 5) as u32 * 250_000;
            assert_eq!(chooser.chance(Fault::Reset, rate), rng.chance(rate));
            let n = 1 + i % 9;
            assert_eq!(chooser.below(Kind::Size, n), rng.below(n));
            assert_eq!(chooser.below(Kind::Pick, n), rng.below(n));
        }
    }
}

#[test]
fn answers_are_taken_in_order_and_each_decision_recorded() {
    let mut chooser = scripted(&[1, 0, 2, 1], 5);
    assert!(chooser.chance(Fault::Reset, 10));
    assert!(!chooser.chance(Fault::Delay, 10));
    assert_eq!(chooser.below(Kind::Pick, 3), 2);
    assert_eq!(chooser.below(Kind::Odds, 8), 1);
    let s = script(&chooser);
    let asked: Vec<(Asked, u16)> = s.asked().iter().map(|d| (d.asked(), d.answers())).collect();
    assert_eq!(
        asked,
        vec![
            (Asked::Fault(Fault::Reset), 2),
            (Asked::Fault(Fault::Delay), 2),
            (Asked::Draw(Kind::Pick), 3),
            (Asked::Draw(Kind::Odds), 2),
        ]
    );
    assert_eq!(s.used(), 4);
    assert_eq!(
        s.given(),
        [1, 0, 2, 1],
        "one answer for each decision asked"
    );
    assert_eq!(s.budget(), 4, "one fault fired");
    assert!(!s.overrun());
}

#[test]
fn a_fault_at_rate_zero_and_a_draw_with_one_outcome_are_not_asked() {
    let mut chooser = scripted(&[], 3);
    assert!(!chooser.chance(Fault::Reset, 0));
    assert_eq!(chooser.below(Kind::Pick, 1), 0);
    assert_eq!(chooser.below(Kind::Size, 1), 0);
    assert_eq!(chooser.below(Kind::Odds, 1), 0);
    let s = script(&chooser);
    assert!(s.asked().is_empty());
    assert_eq!(s.next(), None, "nothing was asked, so nothing ran out");
}

#[test]
fn sizes_try_the_smallest_the_largest_and_the_middle() {
    let answers = |n: u64| -> Vec<u64> {
        let count = match n {
            2 => 2,
            _ => 3,
        };
        (0..count)
            .map(|i| scripted(&[i], 0).below(Kind::Size, n))
            .collect()
    };
    assert_eq!(answers(100), vec![0, 99, 50]);
    assert_eq!(answers(3), vec![0, 2, 1]);
    assert_eq!(answers(2), vec![0, 1]);
    let mut chooser = scripted(&[], 0);
    let _: u64 = chooser.below(Kind::Size, 4096);
    assert_eq!(
        script(&chooser).next().map(Decision::answers),
        Some(3),
        "a size has three answers however large"
    );
}

#[test]
fn odds_try_zero_and_one() {
    assert_eq!(scripted(&[0], 0).below(Kind::Odds, 8), 0);
    assert_eq!(scripted(&[1], 0).below(Kind::Odds, 8), 1);
}

#[test]
fn a_spent_budget_turns_every_fault_off_reordering_included() {
    let mut chooser = scripted(&[1], 1);
    assert!(
        chooser.chance(Fault::Reset, 10),
        "the one fault the budget allows"
    );
    assert!(
        !chooser.chance(Fault::ShortSend, 10),
        "no budget left: not asked"
    );
    assert!(
        !chooser.chance(Fault::Reorder, 10),
        "reordering spends it too"
    );
    assert!(!chooser.chance(Fault::Delay, 10), "and so do delays");
    let s = script(&chooser);
    assert_eq!(s.used(), 1);
    assert_eq!(s.budget(), 0);
}

#[test]
fn a_fault_made_free_fires_whatever_the_budget() {
    let mut chooser = Chooser::scripted(Script::new(&[1, 1, 1], 1).free(Fault::Delay));
    assert!(chooser.chance(Fault::Delay, 10));
    assert!(chooser.chance(Fault::Reorder, 10), "spends the one");
    assert!(!chooser.chance(Fault::Reorder, 10), "the budget is spent");
    assert!(chooser.chance(Fault::Delay, 10), "delay stays free");
}

#[test]
fn where_the_list_runs_out_is_kept_and_the_rest_answered_zero() {
    let mut chooser = scripted(&[2], 4);
    assert_eq!(chooser.below(Kind::Pick, 3), 2);
    assert_eq!(chooser.below(Kind::Pick, 5), 0, "past the end");
    assert!(!chooser.chance(Fault::Reset, 10), "past the end");
    let s = script(&chooser);
    assert!(s.overrun());
    let next = s.next().expect("the first decision past the end");
    assert_eq!((next.asked(), next.answers()), (Asked::Draw(Kind::Pick), 5));
    assert_eq!(s.asked().len(), 1, "nothing past the end is recorded");
    assert_eq!(s.budget(), 4, "nothing past the end fires");
}

#[test]
#[should_panic(expected = "out of range")]
fn an_answer_out_of_range_is_refused() {
    let _: u64 = scripted(&[3], 0).below(Kind::Pick, 3);
}

#[test]
fn the_same_list_gives_the_same_run() {
    let list = full_list(BENIGN, 3);
    assert!(
        list.len() > 4,
        "the echo asked only {} decisions",
        list.len()
    );
    let (first, a) = echo_with(scripted(&list, 3), BENIGN);
    let (second, b) = echo_with(scripted(&list, 3), BENIGN);
    assert_eq!(first, second, "trace hashes");
    assert_eq!(
        echo_digest(scripted(&list, 3)),
        echo_digest(scripted(&list, 3)),
        "the runs end in the same state"
    );
    assert_eq!(script(&a).asked(), script(&b).asked());
    assert!(!script(&a).overrun(), "the list answers every decision");
    assert_eq!(script(&a).used(), list.len());
}

#[test]
fn another_list_gives_another_run() {
    let list = full_list(BENIGN, 3);
    let (all, _) = echo_with(scripted(&list, 3), BENIGN);
    let (none, _) = echo_with(scripted(&vec![0; list.len()], 3), BENIGN);
    assert_ne!(all, none, "faults fired in one run and not the other");
}

#[test]
fn a_fault_turned_off_is_never_asked_and_never_happens() {
    let faults = BENIGN.with_reset(0);
    let list = full_list(faults, 3);
    let (_, chooser) = echo_with(scripted(&list, 3), faults);
    let s = script(&chooser);
    assert!(!s.asked().is_empty());
    assert!(
        s.asked()
            .iter()
            .all(|d| d.asked() != Asked::Fault(Fault::Reset)),
        "a reset at rate zero was asked"
    );
}

#[test]
fn without_faults_only_the_order_of_completions_is_asked() {
    let list = full_list(Faults::NONE, 3);
    let (_, chooser) = echo_with(scripted(&list, 3), Faults::NONE);
    assert!(script(&chooser)
        .asked()
        .iter()
        .all(|d| matches!(d.asked(), Asked::Draw(_))));
}

#[test]
fn an_empty_list_stops_at_the_first_decision_with_more_than_one_answer() {
    let (_, chooser) = echo_with(scripted(&[], 3), BENIGN);
    let s = script(&chooser);
    let next = s.next().expect("an echo under faults asks something");
    assert!(next.answers() >= 2);
    assert!(s.overrun());
    assert_eq!(s.used(), 0);
}

#[test]
fn faults_fired_never_exceed_the_budget() {
    for budget in [0, 1, 2] {
        let list = full_list(BENIGN, budget);
        let (_, chooser) = echo_with(scripted(&list, budget), BENIGN);
        let s = script(&chooser);
        let fired = s
            .asked()
            .iter()
            .zip(&list)
            .filter(|(d, &a)| a == 1 && matches!(d.asked(), Asked::Fault(_)))
            .count();
        assert!(fired <= budget as usize, "budget {budget}, {fired} fired");
        assert_eq!(s.budget(), budget - fired as u32);
        assert!(
            !s.overrun(),
            "budget {budget}: the list answers every decision"
        );
    }
}

#[test]
fn past_the_end_a_seeded_script_answers_on_in_range_and_alike() {
    let answers = |seed| {
        let mut chooser = Chooser::scripted(Script::new(&[1], 0).beyond(seed));
        let got: Vec<u64> = (2..40).map(|n| chooser.below(Kind::Pick, n)).collect();
        let s = script(&chooser);
        assert!(!s.overrun(), "nothing past the end overruns");
        assert_eq!(
            (s.used(), s.past()),
            (1, 37),
            "the first draw takes the list's answer"
        );
        assert_eq!(s.asked().len(), 1, "nothing past the end is recorded");
        got
    };
    let a = answers(9);
    assert!(a.iter().zip(2..).all(|(&x, n)| x < n), "in range: {a:?}");
    assert_eq!(a, answers(9));
    assert_ne!(a, answers(10));
}

#[test]
fn an_order_budget_bounds_departures_from_the_first_order() {
    let mut chooser = Chooser::scripted(Script::new(&[2, 0, 1], 0).orders(2));
    assert_eq!(chooser.below(Kind::Pick, 3), 2, "the first departure");
    assert_eq!(
        chooser.below(Kind::Pick, 3),
        0,
        "the first order spends nothing"
    );
    assert_eq!(chooser.below(Kind::Pick, 3), 1, "the second departure");
    assert_eq!(chooser.below(Kind::Pick, 3), 0, "none left: not asked");
    assert_eq!(chooser.below(Kind::Size, 9), 0, "past the end");
    let s = script(&chooser);
    assert_eq!(s.used(), 3);
    assert_eq!(s.orders_left(), Some(0));
    let next = s.next().expect("the size past the end was asked");
    assert_eq!(
        next.asked(),
        Asked::Draw(Kind::Size),
        "a spent order budget asks no pick"
    );
}

/// A driver's acts are each tried and spend nothing: not the fault budget,
/// and not the departures from the first order.
#[test]
fn an_act_asks_every_outcome_and_spends_neither_budget() {
    let mut c = Chooser::scripted(Script::new(&[2, 1], 0).orders(0));
    assert_eq!(c.below(Kind::Act, 3), 2);
    assert_eq!(c.below(Kind::Act, 5), 1);
    let s = script(&c);
    assert_eq!(s.budget(), 0);
    assert_eq!(s.orders_left(), Some(0));
    let asked: Vec<(Asked, u16)> = s.asked().iter().map(|d| (d.asked(), d.answers())).collect();
    assert_eq!(
        asked,
        [(Asked::Draw(Kind::Act), 3), (Asked::Draw(Kind::Act), 5)]
    );
    // An act with one outcome is not asked; seeded, an act draws as any
    // other draw does.
    assert_eq!(c.below(Kind::Act, 1), 0);
    assert_eq!(script(&c).asked().len(), 2);
    let (mut a, mut b) = (Chooser::seeded(9), Prng::new(9));
    for n in [3, 7, 100] {
        assert_eq!(a.below(Kind::Act, n), b.below(n));
    }
}

/// A driver's power loss and placed faults spend the fault budget like
/// the simulator's own.
#[test]
fn a_drivers_faults_spend_the_budget() {
    let mut c = scripted(&[1, 1], 1);
    assert!(c.chance(Fault::PowerLoss, 10_000));
    assert!(!c.chance(Fault::Placed, 10_000), "the budget is spent");
    assert_eq!(script(&c).asked().len(), 1);
}

/// A draw of a kind a script takes as usual is not asked, and gives the
/// common side of odds, the middle of a wait; other kinds are asked still.
#[test]
fn a_kind_taken_as_usual_is_not_asked() {
    let mut c = Chooser::scripted(Script::new(&[1], 0).usual(Kind::Odds).usual(Kind::Wait));
    assert_ne!(c.below(Kind::Odds, 8), 0, "the common side of one in eight");
    assert_eq!(c.below(Kind::Wait, 48), 24);
    assert!(script(&c).asked().is_empty());
    assert_eq!(c.below(Kind::Size, 48), 47);
    assert_eq!(script(&c).asked().len(), 1);
    let (mut a, mut b) = (Chooser::seeded(5), Prng::new(5));
    assert_eq!(
        a.below(Kind::Wait, 48),
        b.below(48),
        "seeded, a wait draws as before"
    );
}
