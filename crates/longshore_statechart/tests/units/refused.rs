// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! What the compiler must print for each fixture of `tests/fixtures/bin`
//! (contract S3): the table the test `fixtures` holds its output to.

/// The fixtures that keep every rule, the limits among them: they
/// compile.
pub(super) const ACCEPTED: &[&str] = &["choices_most", "good", "levels_most", "states_most"];

/// A fixture, and what the compiler prints for it: the error's code, or
/// its text where it has none, and the names it gives. A place
/// (`file.rs:line:column`) is that of the name in the declaration, where
/// the contract has the error reported at the name. What begins with
/// `!` is what it must not print: the error of another rule.
pub(super) const REFUSED: &[(&str, &[&str])] = &[
    (
        "top_unknown",
        &["error[E0599]", "`nowhere`", "top_unknown.rs:12:16"],
    ),
    (
        "initial_unknown",
        &["error[E0599]", "`nowhere`", "initial_unknown.rs:13:26"],
    ),
    (
        "history_unknown",
        &["error[E0599]", "`nowhere`", "history_unknown.rs:13:45"],
    ),
    (
        "choice_empty",
        &[
            "error: a choice ends in `[else]`: state `a`, signal `A`",
            "!error[E0080]",
        ],
    ),
    (
        "choice_malformed",
        &["error: no rules expected", "!a choice ends in"],
    ),
    (
        "choice_too_deep",
        &[
            "error[E0080]",
            "state `a` has a choice nested more than 15 deep",
        ],
    ),
    (
        "exit_twice",
        &[
            "error[E0080]",
            "state `a` has two entry, exit, initial or history items",
        ],
    ),
    (
        "initial_twice",
        &[
            "error[E0080]",
            "state `a` has two entry, exit, initial or history items",
        ],
    ),
    (
        "history_twice",
        &[
            "error[E0080]",
            "state `a` has two entry, exit, initial or history items",
        ],
    ),
    (
        "pass_plain",
        &[
            "error[E0080]",
            "state `b` leaves `A` to its parent as all it does with it",
        ],
    ),
    (
        "initial_to_itself",
        &[
            "error[E0080]",
            "the initial transition of `a` does not lead below it",
        ],
    ),
    (
        "unreachable_island",
        &["error[E0080]", "state `b` cannot be reached"],
    ),
    (
        "history_undeclared_in_a_branch",
        &[
            "error[E0080]",
            "state `c` enters the history of `a`, which declares none",
        ],
    ),
    (
        "word_as_a_guard",
        &[
            "error[E0080]",
            "`pass` is one of the notation's words",
            "!error[E0599]",
        ],
    ),
    (
        "word_as_an_entry_action",
        &[
            "error[E0080]",
            "`exit` is one of the notation's words",
            "!error[E0599]",
        ],
    ),
    (
        "target_unknown",
        &["error[E0599]", "`nowhere`", "target_unknown.rs:13:20"],
    ),
    (
        "parent_unknown",
        &[
            "error[E0599]",
            "`nowhere`",
            "parent_unknown.rs:13:14",
            "state `a` has a parent that is no state: `nowhere`",
        ],
    ),
    (
        "action_unknown",
        &["error[E0599]", "`missing`", "action_unknown.rs:13:19"],
    ),
    (
        "guard_unknown",
        &["error[E0599]", "`missing`", "guard_unknown.rs:13:20"],
    ),
    (
        "signal_unknown",
        &["error[E0599]", "`Z`", "signal_unknown.rs:13:15"],
    ),
    (
        "action_arguments",
        &["error[E0061]", "action_arguments.rs:13:19"],
    ),
    (
        "edge_arguments",
        &["error[E0061]", "edge_arguments.rs:13:23"],
    ),
    ("guard_result", &["error[E0308]", "expected `bool`"]),
    ("guard_mutable", &["error[E0308]", "`&mut Cx`"]),
    ("guard_as_action", &["error[E0308]", "found `()`"]),
    ("action_as_guard", &["error[E0308]", "`&mut Cx`"]),
    (
        "choice_without_else",
        &["error: a choice ends in `[else]`: state `a`, signal `A`"],
    ),
    (
        "choice_after_else",
        &["error: a choice ends in `[else]`: state `a`, signal `A`"],
    ),
    (
        "not_an_item",
        &["error: no rules expected", "not_an_item.rs:13:17"],
    ),
    ("state_twice", &["error[E0428]", "`a`"]),
    (
        "signal_twice_in_a_row",
        &["error[E0080]", "state `a` handles `A` twice"],
    ),
    (
        "signal_twice_in_two_rows",
        &["error[E0080]", "state `a` handles `A` twice"],
    ),
    (
        "guard_twice",
        &["error[E0080]", "state `a` has guard `ok` twice in a choice"],
    ),
    (
        "entry_twice",
        &[
            "error[E0080]",
            "state `a` has two entry, exit, initial or history items",
        ],
    ),
    (
        "items_out_of_order",
        &["error[E0080]", "the items of state `a` stand out of order"],
    ),
    (
        "parent_later",
        &[
            "error[E0080]",
            "state `b` is declared before its parent `a`",
        ],
    ),
    (
        "parent_interrupted",
        &[
            "error[E0080]",
            "state `d` is declared after `c`, which is not below its parent",
        ],
    ),
    (
        "initial_outside",
        &[
            "error[E0080]",
            "the initial transition of `a` does not lead below it",
        ],
    ),
    (
        "history_shallow_default",
        &[
            "error[E0080]",
            "the history of `a` has a default that is not a substate of it",
        ],
    ),
    (
        "history_deep_default",
        &[
            "error[E0080]",
            "the history of `a` has a default that is not a substate of it",
        ],
    ),
    (
        "initial_missing",
        &[
            "error[E0080]",
            "state `a` has substates and no initial transition",
        ],
    ),
    (
        "initial_in_a_leaf",
        &[
            "error[E0080]",
            "state `a` has an initial transition or a history and no substates",
        ],
    ),
    (
        "history_in_a_leaf",
        &[
            "error[E0080]",
            "state `a` has an initial transition or a history and no substates",
        ],
    ),
    (
        "history_undeclared",
        &[
            "error[E0080]",
            "state `c` enters the history of `a`, which declares none",
        ],
    ),
    (
        "unreachable",
        &["error[E0080]", "state `b` cannot be reached"],
    ),
    (
        "unreachable_below_a_parent",
        &["error[E0080]", "state `a2` cannot be reached"],
    ),
    (
        "pass_after_action",
        &[
            "error[E0080]",
            "state `b` leaves `A` to its parent after an action",
        ],
    ),
    (
        "pass_alone",
        &[
            "error[E0080]",
            "state `b` leaves `A` to its parent as all it does with it",
        ],
    ),
    (
        "word_as_a_state",
        &["error[E0080]", "`deep` is one of the notation's words"],
    ),
    (
        "word_as_an_action",
        &[
            "error[E0080]",
            "`shallow` is one of the notation's words",
            "!error[E0599]",
        ],
    ),
    (
        "too_deep",
        &["error[E0080]", "state `l16` lies more than 15 levels deep"],
    ),
    (
        "states_too_many",
        &["error[E0080]", "a machine has at most 255 states"],
    ),
    (
        "rows_too_many",
        &["error[E0080]", "a machine has at most 65,535 rows"],
    ),
];
