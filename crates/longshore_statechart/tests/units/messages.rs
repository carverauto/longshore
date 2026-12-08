// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What a broken rule says (contract S3): a message cut to its most
//! bytes keeps the characters that stand whole before the cut.

use longshore_statechart::Graph;

/// A name of 120 two-byte characters: the message's 200th byte falls
/// inside one.
const LONG: &str = "ääääääääääääääääääääääääääääääääääääääääääääääääääääääääääää\
                    ääääääääääääääääääääääääääääääääääääääääääääääääääääääääääää";

#[test]
fn a_message_cut_inside_a_character_keeps_the_name_before_it() {
    assert_eq!(LONG.chars().count(), 120);
    // The state named `LONG` cannot be reached. `checked` runs as well
    // when it is called, and stops with the message the compiler prints.
    let stopped = std::panic::catch_unwind(|| {
        Graph::<3>::new()
            .top("a", "")
            .place("a", "")
            .place(LONG, "")
            .checked()
    });
    let Err(payload) = stopped else {
        panic!("a state that cannot be reached is refused");
    };
    let said = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap();
    // `state `` is 7 bytes; 96 characters more make 199, and the 97th
    // would end at 201.
    let kept: String = core::iter::once("state `")
        .chain(core::iter::repeat_n("ä", 96))
        .collect();
    assert_eq!(said, kept);
}
