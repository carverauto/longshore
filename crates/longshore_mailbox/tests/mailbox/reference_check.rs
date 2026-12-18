// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! The mailbox's reference model, checked for every order of its calls:
//! two callers with `call` futures and a raw caller with a tag, two slots,
//! a queue of two, one stop, and a receiver that takes, answers and closes.

#[cfg(test)]
#[path = "reference.rs"]
#[expect(
    dead_code,
    reason = "the reference is shared; this check uses part of it"
)]
mod reference;

#[cfg(longshore_mutant = "mailbox_tag_leaks_slot")]
use reference::checks::ONE_HOLDER;
use reference::checks::{CASES, PROPERTIES};
use reference::{Op, Reference};
use ultrastate_sweep::{Model, Property};

/// Every enabled call is an action; the state is the reference itself.
#[derive(Clone)]
struct Calls;

#[cfg(test)]
fn holds<const I: usize>(_: &Calls, s: &Reference) -> bool {
    s.holds()[I]
}

#[cfg(test)]
fn reached<const I: usize>(_: &Calls, s: &Reference) -> bool {
    s.reached(I)
}

impl Model for Calls {
    type State = Reference;
    type Action = Op;

    fn init_states(&self) -> Vec<Reference> {
        vec![Reference::new()]
    }

    fn actions(&self, state: &Reference, actions: &mut Vec<Op>) {
        actions.extend(state.enabled());
    }

    fn next_state(&self, state: &Reference, op: Op) -> Option<Reference> {
        let mut next = state.clone();
        let _: reference::Ret = next.apply(op);
        Some(next)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        let holds: [fn(&Calls, &Reference) -> bool; 5] =
            [holds::<0>, holds::<1>, holds::<2>, holds::<3>, holds::<4>];
        let reached: [fn(&Calls, &Reference) -> bool; 5] = [
            reached::<0>,
            reached::<1>,
            reached::<2>,
            reached::<3>,
            reached::<4>,
        ];
        let mut properties = vec![Property::always(
            "every call that can still be made ends, and nothing is left waiting",
            |_, s: &Reference| s.ended() || !s.enabled().is_empty(),
        )];
        properties.extend(
            PROPERTIES
                .iter()
                .zip(holds)
                .map(|(n, f)| Property::always(n, f)),
        );
        properties.extend(
            CASES
                .iter()
                .zip(reached)
                .map(|(n, f)| Property::sometimes(n, f)),
        );
        properties
    }
}

#[test]
fn every_order_of_calls_keeps_the_mailboxs_properties() {
    let checker = Calls
        .checker()
        .threads(std::thread::available_parallelism().map_or(1, usize::from))
        .spawn_bfs()
        .join();
    let receipt = checker.receipt();
    println!(
        "reference: {} states, depth {}; three callers, two slots, a queue of two",
        receipt.states(),
        receipt.depth()
    );
    #[cfg(not(longshore_mutant = "mailbox_tag_leaks_slot"))]
    if let Err(e) = checker.assert_properties() {
        panic!("{e}");
    }
    #[cfg(longshore_mutant = "mailbox_tag_leaks_slot")]
    assert!(
        checker.discovery(ONE_HOLDER).is_some(),
        "the mutant returns a tag without freeing its slot, and must be found"
    );
}
