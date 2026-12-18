// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The explorer, on a toy: a counter that each step adds 1, 2 or 3 to, as
//! a scripted chooser picks, until it reaches its goal. Each knob of the
//! toy is a fault the explorer must catch: an invariant broken, a run stuck
//! at its end, a cycle, a bound on steps, a time limit, a case no run
//! reaches, and a digest that leaves out a field.

#[cfg(test)]
use longshore_explore as explore;

/// The snapshot explorer keeps a world in an arena this allocator gives it;
/// everything else goes to the system's.
#[cfg(unix)]
#[global_allocator]
static ALLOC: explore::arena::Arena<std::alloc::System> =
    explore::arena::Arena::new(std::alloc::System);

use explore::{
    check, explore, replay_broken, Bounds, Failure, Limit, Scenario, Seen, Stepped, FINISHED,
    NO_CYCLE, SETTLED,
};
use longshore_common::digest::Digester;
use longshore_sim::choose::{Chooser, Kind};
use std::time::Duration;

#[derive(Clone, Copy)]
struct Toy {
    goal: u32,
    /// An invariant: the count never equals this.
    never: Option<u32>,
    /// The toy never settles.
    stuck: bool,
    /// The count wraps at three and never ends.
    wraps: bool,
    /// The count never ends.
    endless: bool,
    /// A hidden count that changes later steps and is left out of the digest.
    hidden: bool,
    /// A case no run reaches.
    unreachable_case: bool,
    bounds: Bounds,
}

impl Toy {
    fn new(goal: u32) -> Toy {
        Toy {
            goal,
            never: None,
            stuck: false,
            wraps: false,
            endless: false,
            hidden: false,
            unreachable_case: false,
            // The toy draws no faults; two audit runs of 16 steps suffice.
            bounds: Bounds::new()
                .faults(0)
                .audit(2, 16)
                .timeout(Duration::from_secs(20)),
        }
    }
}

struct Count {
    chooser: Chooser,
    value: u32,
    /// How many times 2 was added.
    twos: u32,
}

impl Scenario for Toy {
    type Run = Count;

    fn build(&self, chooser: Chooser) -> Count {
        Count {
            chooser,
            value: 0,
            twos: 0,
        }
    }

    fn chooser<'r>(&self, run: &'r Count) -> &'r Chooser {
        &run.chooser
    }

    fn step(&self, run: &mut Count) -> Stepped {
        let add = 1 + run.chooser.below(Kind::Pick, 3) as u32;
        let extra = u32::from(self.hidden && run.twos % 2 == 1);
        run.twos += u32::from(add == 2);
        run.value += add + extra;
        if self.wraps {
            run.value %= 3;
        }
        if run.value >= self.goal && !self.wraps && !self.endless {
            Stepped::Ended
        } else {
            Stepped::Going
        }
    }

    fn digest(&self, run: &Count, d: &mut Digester) {
        d.add(&run.value);
        if !self.hidden {
            d.add(&(run.twos % 2));
        }
    }

    fn seen(&self, run: &Count) -> Seen {
        let mut seen = Seen::new().settled(!self.stuck);
        if self.never == Some(run.value) {
            seen = seen.broken(0);
        }
        if run.value == 2 {
            seen = seen.reached(0);
        }
        if self.unreachable_case && run.value == 1_000 {
            seen = seen.reached(1);
        }
        seen
    }

    fn invariants(&self) -> &'static [&'static str] {
        &["the count is never the forbidden value"]
    }

    fn cases(&self) -> &'static [&'static str] {
        if self.unreachable_case {
            &["the count is 2", "the count is 1000"]
        } else {
            &["the count is 2"]
        }
    }

    fn bounds(&self) -> Bounds {
        self.bounds
    }
}

#[test]
fn a_toy_within_its_bounds_is_covered_and_its_states_merged() {
    let report = explore(&Toy::new(30));
    assert!(!report.sampled);
    // Without merging, the lists of answers number in the millions; merged
    // by digest, the states are about the values times the parities, and
    // the answers given in the step before.
    assert!(report.states < 300, "{report}");
    assert!(report.deepest >= 10, "{report}");
}

#[test]
fn a_broken_invariant_fails_with_the_shortest_list_that_breaks_it() {
    let toy = Toy {
        never: Some(6),
        ..Toy::new(30)
    };
    let failure = check(&toy).unwrap_err();
    let Failure::Broken { property, answers } = failure else {
        panic!("{failure}");
    };
    assert_eq!(property, "the count is never the forbidden value");
    assert_eq!(answers.len(), 2, "6 is 3 + 3: {answers:?}");
    assert_eq!(
        replay_broken(&toy, &answers),
        [property],
        "a run stopped by a broken invariant is not also an unsettled end"
    );
}

#[test]
fn a_run_stuck_at_its_end_fails_as_a_lack_of_progress() {
    let toy = Toy {
        stuck: true,
        ..Toy::new(5)
    };
    let failure = check(&toy).unwrap_err();
    assert!(
        matches!(&failure, Failure::Broken { property, .. } if *property == SETTLED),
        "{failure}"
    );
}

#[test]
fn coming_back_to_a_state_passed_is_a_cycle() {
    let toy = Toy {
        wraps: true,
        ..Toy::new(5)
    };
    let failure = check(&toy).unwrap_err();
    let Failure::Broken { property, answers } = &failure else {
        panic!("{failure}");
    };
    assert_eq!(*property, NO_CYCLE);
    assert_eq!(replay_broken(&toy, answers), [NO_CYCLE]);
}

#[test]
fn a_run_longer_than_its_bound_is_cut_and_fails() {
    let toy = Toy {
        bounds: Bounds::new().steps(4),
        ..Toy::new(30)
    };
    let failure = check(&toy).unwrap_err();
    assert!(
        matches!(&failure, Failure::Broken { property, answers } if *property == FINISHED && answers.len() == 4),
        "{failure}"
    );
}

#[test]
fn a_space_that_outlasts_its_time_limit_on_one_thread_is_not_covered() {
    let toy = Toy {
        endless: true,
        bounds: Bounds::new()
            .threads(1)
            .steps(1_000_000)
            .timeout(Duration::from_millis(300)),
        ..Toy::new(5)
    };
    let failure = check(&toy).unwrap_err();
    assert!(
        matches!(
            failure,
            Failure::NotCovered { limit: Limit::Time(t), .. } if t == Duration::from_millis(300)
        ),
        "{failure}"
    );
}

#[test]
fn a_space_that_outgrows_its_state_limit_is_not_covered() {
    let toy = Toy {
        endless: true,
        bounds: Bounds::new().steps(1_000_000).states(2_000),
        ..Toy::new(5)
    };
    let failure = check(&toy).unwrap_err();
    // The limit counts every state generated, so it is reached before as
    // many distinct ones are, and the failure says which limit stopped it.
    let Failure::NotCovered {
        states,
        generated,
        limit,
    } = failure
    else {
        panic!("{failure}");
    };
    assert_eq!(limit, Limit::States(2_000), "{failure}");
    assert!(generated >= 2_000 && states <= generated, "{failure}");
}

#[test]
fn a_case_no_run_reaches_fails() {
    let toy = Toy {
        unreachable_case: true,
        ..Toy::new(30)
    };
    assert_eq!(
        check(&toy).unwrap_err(),
        Failure::NeverReached("the count is 1000")
    );
}

#[test]
fn a_field_left_out_of_the_digest_is_caught_by_the_audit() {
    let toy = Toy {
        hidden: true,
        ..Toy::new(30)
    };
    let failure = check(&toy).unwrap_err();
    let Failure::Audit(found) = &failure else {
        panic!("{failure}");
    };
    assert!(!found.is_empty());
}

#[test]
fn a_list_that_breaks_nothing_replays_clean() {
    assert!(replay_broken(&Toy::new(30), &[0, 1, 2]).is_empty());
}

#[test]
fn a_sampled_exploration_says_so() {
    let toy = Toy {
        bounds: Bounds::new().sampling().timeout(Duration::from_millis(200)),
        ..Toy::new(30)
    };
    let report = explore(&toy);
    assert!(report.sampled);
    assert!(report.to_string().starts_with("sampled"), "{report}");
}

#[test]
fn an_order_budget_bounds_the_departures_from_the_first_pick() {
    let bounded = |orders| {
        let toy = Toy {
            bounds: Toy::new(30).bounds.orders(orders),
            ..Toy::new(30)
        };
        explore(&toy)
    };
    let (none, one) = (bounded(0), bounded(1));
    let all = explore(&Toy::new(30));
    // With no departure the toy only ever adds 1: nothing is left to
    // decide, and the one run is one state.
    assert_eq!((none.states, none.deepest), (1, 1), "{none}");
    assert!(
        none.states < one.states && one.states < all.states,
        "{none}; {one}; {all}"
    );
    assert!(none.to_string().contains("0 departures"), "{none}");
}

#[test]
fn with_repeats_allowed_coming_back_to_a_state_is_a_merge() {
    // The wrapping toy fails as a cycle by default (above); allowed to
    // repeat, its states merge and the exploration covers them.
    let toy = Toy {
        wraps: true,
        bounds: Toy::new(5).bounds.repeats_allowed(),
        ..Toy::new(5)
    };
    let report = check(&toy).unwrap_or_else(|f| panic!("{f}"));
    assert!(report.states <= 30, "{report}");
}

/// A kind the bounds take as usual is not explored: the toy's every pick
/// takes its first answer, and one path is all there is.
#[test]
fn a_kind_taken_as_usual_is_not_explored() {
    let toy = Toy::new(5);
    let usual = Toy {
        bounds: toy.bounds.usual(&[Kind::Pick]),
        ..Toy::new(5)
    };
    let (all, one) = (explore(&toy), explore(&usual));
    assert!(all.states > one.states, "{all} against {one}");
    assert_eq!(one.states, 1, "{one}");
}

/// A list from another run, with an answer out of range for the decision it
/// is given to, stops the replay instead of exploring a run no list made.
#[test]
#[should_panic(expected = "the run differs from the one that made the list")]
fn a_list_that_departs_from_its_run_aborts() {
    let _: Vec<&str> = replay_broken(&Toy::new(5), &[3]);
}
