// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The chooser in the simulator: a list of answers decides a run, asks
//! only the faults that are on, keeps to its fault budget, and says where
//! it ran out. The chooser's own rules are tested in `ultrastate_sim`.

use longshore_common::digest::digest_of;
use longshore_common::io::{Completions, Limits};
use longshore_sim::choose::{Asked, Chooser, Fault, Script};
use longshore_sim::scenario::echo;
use longshore_sim::{Faults, SimIo};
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
            .all(|d| d.asked() != Asked::Fault(Fault::RESET)),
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
        assert_eq!(s.faults_left(), budget - fired as u32);
        assert!(
            !s.overrun(),
            "budget {budget}: the list answers every decision"
        );
    }
}

#[test]
fn trait_qualified_and_generic_longshore_faults_compile_and_match() {
    use longshore_sim::choose::LongshoreFaults;

    fn reset_of<T: LongshoreFaults>() -> Fault {
        T::RESET
    }

    assert_eq!(<Fault as LongshoreFaults>::RESET, Fault::RESET);
    assert_eq!(reset_of::<Fault>(), Fault::RESET);
    assert_eq!(
        <Fault as LongshoreFaults>::CONNECT_REFUSED,
        Fault::CONNECT_REFUSED
    );
    assert_eq!(<Fault as LongshoreFaults>::SHORT_SEND, Fault::SHORT_SEND);
    assert_eq!(
        <Fault as LongshoreFaults>::PARTIAL_RECV,
        Fault::PARTIAL_RECV
    );
    assert_eq!(<Fault as LongshoreFaults>::DELAY, Fault::DELAY);
    assert_eq!(<Fault as LongshoreFaults>::UDP_DROP, Fault::UDP_DROP);
    assert_eq!(<Fault as LongshoreFaults>::REORDER, Fault::REORDER);
    assert_eq!(<Fault as LongshoreFaults>::LOSS, Fault::LOSS);
    assert_eq!(<Fault as LongshoreFaults>::DUPLICATE, Fault::DUPLICATE);
    assert_eq!(<Fault as LongshoreFaults>::POWER_LOSS, Fault::POWER_LOSS);
    assert_eq!(<Fault as LongshoreFaults>::PLACED, Fault::PLACED);
}
