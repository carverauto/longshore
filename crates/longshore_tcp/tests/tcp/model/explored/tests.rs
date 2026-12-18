// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The explorations of `Net` over plain connections. Each is bounded by the
//! calls a run makes and which (its palette), the frames it sends, and the
//! faults it may meet; the bounds kept for CI are measured in
//! `openspec/changes/add-protocol-explorations/design.md`.

use super::{Nets, DELIVERY, DIRECT, ENDED, ENDINGS, HELD, HOLDS, PAGES, RECEIVED, RING};
use crate::explore::{
    self, explore, explore_replayed, Bounds, ExploreError, ExploreReport, Scenario, Stepped,
};
use crate::model::world::Campaign;
use longshore_sim::choose::{Chooser, Kind as Draw};
use std::time::Duration;

/// Within `faults` faults and the first order of completions, for at most
/// a quarter of an hour; the bound on states is out of the way.
fn bounds(faults: u32) -> Bounds {
    Bounds::new()
        .faults(faults)
        .orders(0)
        .timeout(Duration::from_secs(900))
        .states(2_000_000_000)
}

/// Explore `scenario`, in the arena or, over TLS, by replay; print what it
/// covered, and fail with what it found, if anything.
fn covered(scenario: &Nets) -> ExploreReport {
    let report = if scenario.in_arena() {
        explore(scenario)
    } else {
        explore_replayed(scenario)
    }
    .unwrap_or_else(|e| panic!("{e}"));
    let test = std::thread::current();
    println!("explore: {}: {report}", test.name().unwrap_or("?"));
    report
}

/// Frames sent, turned through, pulled and released, on a connection
/// receiving in mode `rx`: four calls, up to two frames, one fault.
fn delivery(rx: u32) -> Nets {
    // In pages, how the card cuts its pages and how long it waits are left
    // at their common course: frames arriving whole is what is explored.
    let bounds = if rx == PAGES {
        bounds(1).usual(Draw::Odds).usual(Draw::Wait)
    } else {
        bounds(1)
    };
    // A frame is held when it is its sender's second: in pages four calls
    // do not reach that, so only its arrival is required there.
    let cases: &'static [&'static str] = if rx == PAGES {
        &[RECEIVED]
    } else {
        &[RECEIVED, HELD]
    };
    Nets::new(Campaign::Usual, rx, &DELIVERY, 4, bounds)
        .sends_max(2)
        .cases(cases)
}

/// A connection closed or shut down while a frame moves, under resets.
fn endings() -> Nets {
    Nets::new(Campaign::Resets, RING, &ENDINGS, 4, bounds(1))
        .sends_max(1)
        .cases(&[ENDED])
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
#[cfg_attr(
    longshore_mutant = "tcp_frame_tail_dropped",
    ignore = "built with a deliberate bug; see the mutant's test"
)]
fn frames_through_the_ring_arrive_whole_and_in_order() {
    let report = covered(&delivery(RING));
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn frames_received_directly_arrive_whole_and_in_order() {
    let report = covered(&delivery(DIRECT));
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn frames_received_in_pages_arrive_whole_and_in_order() {
    let report = covered(&delivery(PAGES));
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn a_connection_that_ends_while_a_frame_moves_ends_on_both_sides() {
    let report = covered(&endings());
    assert!(report.states() > 1_000, "{report}");
}

#[test]
#[cfg_attr(
    not(longshore_mutant = "tcp_frame_tail_dropped"),
    ignore = "needs --cfg longshore_mutant=\"tcp_frame_tail_dropped\""
)]
fn a_frame_put_together_short_of_its_last_byte_is_found() {
    let scenario = delivery(RING);
    let failure = explore(&scenario).unwrap_err();
    let ExploreError::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, HOLDS, "{failure}");
    assert_eq!(explore::replay(&scenario, answers).broken(), [HOLDS]);
}

/// One list of answers an exploration printed, replayed:
/// `TCP_EXPLORE=ring:0,1,0 cargo test -p longshore_tcp --release --test
/// tcp_model replay -- --ignored --nocapture`, with the exploration one of
/// `ring`, `direct`, `pages` or `endings`.
#[test]
#[ignore = "replays a list of answers named in TCP_EXPLORE"]
fn replay() {
    let named = std::env::var("TCP_EXPLORE").expect("TCP_EXPLORE=<exploration>:<answers>");
    let (which, list) = named.split_once(':').expect("<exploration>:<answers>");
    let answers: Vec<u16> = list
        .split(',')
        .map(|a| a.trim().parse().expect("an answer"))
        .collect();
    let scenario = match which {
        "ring" => delivery(RING),
        "direct" => delivery(DIRECT),
        "pages" => delivery(PAGES),
        "endings" => endings(),
        other => panic!("no exploration {other}"),
    };
    let mut e = scenario.build(Chooser::scripted(scenario.bounds().script(&answers)));
    while scenario.step(&mut e) == Stepped::Going {}
    println!("broken: {:?}", e.broken());
}

/// A run's digest is the same for the same list of answers and another for
/// another: a frame sent first, or the backend turned.
#[test]
fn one_list_gives_one_digest_and_another_list_another() {
    let scenario = delivery(RING);
    let digest = |answers: &[u16]| {
        let mut e = scenario.build(Chooser::scripted(scenario.bounds().script(answers)));
        let _: Stepped = scenario.step(&mut e);
        let mut d = explore::Digester::new();
        scenario.digest(&e, &mut d);
        d.digest()
    };
    let (turn, send) = (digest(&[0]), digest(&[1, 0, 4]));
    assert_eq!(turn, digest(&[0]));
    assert_eq!(send, digest(&[1, 0, 4]));
    assert_ne!(turn, send);
}

/// Frames sent, turned through, pulled and released on a connection
/// secured by a seeded handshake, receiving in mode `rx`.
#[cfg(feature = "seeded-tls")]
fn delivery_tls(rx: u32, faults: u32) -> Nets {
    Nets::new(Campaign::Usual, rx, &DELIVERY, 4, bounds(faults))
        .tls()
        .sends_max(2)
        .cases(&[RECEIVED])
}

#[test]
#[cfg(feature = "seeded-tls")]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn frames_over_tls_through_the_ring_arrive_whole_and_in_order() {
    let report = covered(&delivery_tls(RING, 1));
    assert!(report.states() > 10_000, "{report}");
}

#[test]
#[cfg(feature = "seeded-tls")]
#[cfg_attr(
    debug_assertions,
    ignore = "an exploration: run in release by scripts/test-explore.sh"
)]
fn frames_over_tls_received_directly_arrive_whole_and_in_order() {
    let report = covered(&delivery_tls(DIRECT, 1));
    assert!(report.states() > 10_000, "{report}");
}
