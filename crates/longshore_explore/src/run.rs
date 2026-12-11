// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! Running an exploration, what it reports, how it fails, and replaying one
//! list of answers as an ordinary test.

use super::model::{Explorer, FINISHED, NO_CYCLE, SETTLED};
use super::replay::{replay, State};
use super::scenario::{Bounds, Scenario};
use stateright::{Checker, Expectation, HasDiscoveries, Model, UniformChooser};
use std::collections::BTreeSet;
use std::fmt;
use std::time::{Duration, Instant};

/// What an exploration covered.
#[derive(Clone, Debug)]
pub struct Report {
    /// Distinct states visited.
    pub states: usize,
    /// States generated, those merged away included: what the bound on
    /// states counts.
    pub generated: usize,
    /// The longest list of answers.
    pub deepest: usize,
    /// How long it took.
    pub elapsed: Duration,
    /// The bounds it ran within.
    pub bounds: Bounds,
    /// Whether it sampled rather than covered.
    pub sampled: bool,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.bounds;
        // Two distinct states share stateright's 64-bit fingerprint with
        // about this chance.
        let collision = (self.states as f64).powi(2) / 2f64.powi(65);
        write!(
            f,
            "{} {} states ({} generated), deepest {} answers, in {:.2?}; within {} faults, {} \
             departures from the first order, {} steps, sizes tried at 0, n - 1 and n / 2; {} \
             threads; fingerprint collision chance {collision:.1e}",
            if self.sampled { "sampled" } else { "covered" },
            self.states,
            self.generated,
            self.deepest,
            self.elapsed,
            b.fault_budget(),
            b.order_budget()
                .map_or("any".to_string(), |n| n.to_string()),
            b.steps_max(),
            b.thread_count(),
        )
    }
}

/// Why an exploration failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// It stopped at a limit before visiting every state: `states` distinct,
    /// `generated` in all.
    NotCovered {
        /// The distinct states visited.
        states: usize,
        /// The states generated, those merged away included.
        generated: usize,
        /// The limit it stopped at.
        limit: Limit,
    },
    /// Two lists merged into one state behaved differently later.
    Audit(Vec<String>),
    /// A property broke; the shortest list of answers that breaks it.
    Broken {
        /// The property that broke.
        property: &'static str,
        /// The shortest list of answers that breaks it.
        answers: Vec<u16>,
    },
    /// No state reached this case.
    NeverReached(&'static str),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::NotCovered {
                states,
                generated,
                limit,
            } => write!(
                f,
                "space not covered: stopped after {states} distinct states ({generated} \
                 generated) at {limit}"
            ),
            Failure::Audit(found) => write!(f, "merge audit: {}", found.join("; ")),
            Failure::Broken { property, answers } => write!(
                f,
                "\"{property}\" broken; replay with the answers {answers:?}"
            ),
            Failure::NeverReached(case) => write!(f, "case never reached: \"{case}\""),
        }
    }
}

/// The limit an exploration stopped at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// Its time.
    Time(Duration),
    /// Its count of generated states, those merged away included.
    States(usize),
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Limit::Time(t) => write!(f, "its time limit of {t:.0?}"),
            Limit::States(n) => write!(f, "its limit of {n} generated states"),
        }
    }
}

/// Explore `scenario`, and panic with the failure if there is one.
pub fn explore<S: Scenario>(scenario: &S) -> Report {
    match check(scenario) {
        Ok(report) => report,
        Err(failure) => panic!("{failure}"),
    }
}

/// Explore `scenario`: every state within its bounds, or a sample if its
/// bounds say so.
pub fn check<S: Scenario>(scenario: &S) -> Result<Report, Failure> {
    let bounds = scenario.bounds();
    // Where the binary allocates through the explorer's arena, the tree is
    // walked on one world, copied and put back; elsewhere, and for a
    // sampled exploration, each state is replayed from the start.
    #[cfg(unix)]
    if !bounds.is_sampling() && scenario.in_arena() && super::arena::installed() {
        return super::snap::check(scenario);
    }
    let builder = Explorer::new(scenario.clone())
        .checker()
        .threads(bounds.thread_count())
        .timeout(bounds.time_limit())
        .target_state_count(bounds.states_max());
    let start = Instant::now();
    if bounds.is_sampling() {
        judge(
            scenario,
            start,
            &builder.spawn_simulation(0, UniformChooser).join(),
        )
    } else {
        judge(scenario, start, &builder.spawn_bfs().join())
    }
}

/// What a finished checker found.
fn judge<S: Scenario, C: Checker<Explorer<S>>>(
    scenario: &S,
    start: Instant,
    checker: &C,
) -> Result<Report, Failure> {
    let bounds = scenario.bounds();
    let report = Report {
        states: checker.unique_state_count(),
        generated: checker.state_count(),
        deepest: checker.max_depth(),
        elapsed: start.elapsed(),
        bounds,
        sampled: bounds.is_sampling(),
    };
    println!("explore: {report}");
    let found = checker.model().audit().found();
    if !found.is_empty() {
        return Err(Failure::Audit(found));
    }
    let properties = checker.model().properties();
    for property in &properties {
        let discovered = checker.discovery(property.name).is_some();
        if property.expectation != Expectation::Sometimes && discovered {
            return Err(Failure::Broken {
                property: property.name,
                answers: shortest(scenario, property.name),
            });
        }
    }
    if report.sampled {
        return Ok(report);
    }
    if !checker.is_done() {
        let limit = if report.generated >= bounds.states_max() {
            Limit::States(bounds.states_max())
        } else {
            Limit::Time(bounds.time_limit())
        };
        return Err(Failure::NotCovered {
            states: report.states,
            generated: report.generated,
            limit,
        });
    }
    for property in &properties {
        if property.expectation == Expectation::Sometimes
            && checker.discovery(property.name).is_none()
        {
            return Err(Failure::NeverReached(property.name));
        }
    }
    Ok(report)
}

/// The shortest list of answers that breaks `property`: one thread visits
/// states in order of depth, and stops at the first that breaks it.
pub(super) fn shortest<S: Scenario>(scenario: &S, property: &'static str) -> Vec<u16> {
    let bounds = scenario.bounds();
    let checker = Explorer::new(scenario.clone())
        .checker()
        .threads(1)
        .timeout(bounds.time_limit())
        .finish_when(HasDiscoveries::AnyOf(BTreeSet::from([property])))
        .spawn_bfs()
        .join();
    checker
        .discovery(property)
        .map(|path| path.last_state().path().to_vec())
        .unwrap_or_default()
}

/// Which of the properties the state `answers` leads to breaks, by name.
pub fn broken<S: Scenario>(scenario: &S, state: &State) -> Vec<&'static str> {
    let seen = state.seen();
    let mut names: Vec<&'static str> = scenario
        .invariants()
        .iter()
        .enumerate()
        .filter(|(i, _)| seen.broken_bits() & (1 << i) != 0)
        .map(|(_, name)| *name)
        .collect();
    if seen.is_cut() {
        names.push(FINISHED);
    }
    if seen.is_cycle() {
        names.push(NO_CYCLE);
    }
    if state.next().is_none()
        && !seen.is_cut()
        && !seen.is_cycle()
        && seen.broken_bits() == 0
        && !seen.is_settled()
    {
        names.push(SETTLED);
    }
    names
}

/// Replay `answers` as an ordinary test, with the scripted chooser and no
/// model checker: the properties the state they lead to breaks.
pub fn replay_broken<S: Scenario>(scenario: &S, answers: &[u16]) -> Vec<&'static str> {
    broken(scenario, &replay(scenario, answers))
}
