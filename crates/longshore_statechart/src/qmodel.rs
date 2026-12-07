// Copyright 2026 Carver Automation Corporation.
//
// Licensed under the Apache License, Version 2.0 (the "License").
// SPDX-License-Identifier: Apache-2.0

//! A machine as a QModel file (contract S6), the text format of the
//! Linear Statechart Notation's reference implementation, `qmodel-1`:
//! flat states that name their superstate, a state's items in the order
//! of its rows, structural elements in column 0 and all others indented
//! by four spaces. Guards and actions are their briefs, as comments, and
//! no code: the file is for drawing there, not for generating code.

use crate::graph::{Kind, Memory, Outcome, Row};

/// A method's name as its brief: spaces for underscores.
fn brief(name: &str) -> String {
    name.replace('_', " ")
}

/// A block: its text on a line of its own, in a CDATA section.
fn block(out: &mut String, tag: &str, text: &str) {
    out.push_str(&format!("    <{tag}><![CDATA[\n{text}\n    ]]></{tag}>\n"));
}

/// A row's action as a block, if it has one.
fn action(out: &mut String, row: &Row) {
    if !row.action.is_empty() {
        block(out, "action", &format!("// {}", brief(row.action)));
    }
}

/// The attributes of a row that leads to a state: its target, and
/// `via="history"` into its history.
fn target(row: &Row) -> String {
    match row.outcome {
        Outcome::Target => format!(" target=\"{}\"", row.target),
        Outcome::History => format!(" target=\"{}\" via=\"history\"", row.target),
        Outcome::None | Outcome::Internal | Outcome::Pass | Outcome::Choice => String::new(),
    }
}

/// The rows from `at` on that are branches at nesting `depth`, each with
/// what is nested in it; the row after them.
fn branches(out: &mut String, rows: &[Row], mut at: usize, depth: u8) -> usize {
    while let Some(row) = rows.get(at).filter(|r| is_branch(r, depth)) {
        let last = row.name == "else";
        let tag = if last { "else" } else { "choice" };
        if last && row.outcome == Outcome::Pass {
            // A choice without `else` leaves the event to the superstate.
            at += 1;
        } else if last && row.action.is_empty() && row.outcome != Outcome::Choice {
            out.push_str(&format!("    <else{}/>\n", target(row)));
            at += 1;
        } else {
            out.push_str(&format!("    <{tag}{}>\n", target(row)));
            if !last {
                block(out, "guard", &format!("// {}", brief(row.name)));
            }
            action(out, row);
            if row.outcome == Outcome::Pass {
                // The format has no outcome that says so of a guard.
                block(out, "action", "// pass: left to the superstate");
            }
            at = branches(out, rows, at + 1, depth + 1);
            out.push_str(&format!("    </{tag}>\n"));
        }
    }
    at
}

/// Whether `row` is a branch at nesting `depth`.
fn is_branch(row: &Row, depth: u8) -> bool {
    row.depth == depth && matches!(row.kind, Kind::Branch | Kind::Choice)
}

/// One row of a state, from `at`; the row after it and after what is
/// nested in it.
fn item(out: &mut String, rows: &[Row], at: usize) -> usize {
    let row = &rows[at];
    let plain = row.action.is_empty();
    match row.kind {
        Kind::Entry => block(out, "entry", &format!("// {}", brief(row.action))),
        Kind::Exit => block(out, "exit", &format!("// {}", brief(row.action))),
        Kind::Initial if plain => out.push_str(&format!("    <initial{}/>\n", target(row))),
        Kind::Initial => {
            out.push_str(&format!("    <initial{}>\n", target(row)));
            action(out, row);
            out.push_str("    </initial>\n");
        }
        Kind::History => {
            let kind = if row.memory == Memory::Deep {
                "deep"
            } else {
                "shallow"
            };
            out.push_str(&format!("    <history type=\"{kind}\"{}/>\n", target(row)));
        }
        Kind::Transition | Kind::Choice | Kind::Branch => {
            let open = format!(
                "    <tran trig=\"{}\"{}",
                row.triggers.join(", "),
                target(row)
            );
            if plain && row.outcome != Outcome::Choice {
                out.push_str(&format!("{open}/>\n"));
            } else {
                out.push_str(&format!("{open}>\n"));
                action(out, row);
                let next = branches(out, rows, at + 1, 1);
                out.push_str("    </tran>\n");
                return next;
            }
        }
        Kind::State => {}
    }
    at + 1
}

/// The machine named `name`, whose rows are `rows`, as a QModel file.
///
/// The format's schema allows only QP's frameworks, so the file names
/// `qpc`, which is not true of the machine, and says so in its `doc`
/// element. A guard whose outcome is `pass` has no like in the format:
/// it is written as a branch whose action says so.
#[must_use]
pub fn to_qmodel(name: &str, rows: &[Row]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <model format=\"qmodel-1\" framework=\"qpc\">\n    <doc><![CDATA[\n\
         The machine {name}, exported from its declaration in Rust (longshore_statechart)\n\
         to be drawn. The framework named is not the machine's: the format allows only\n\
         QP's. Guards and actions are their names, as comments, and no code; the file is\n\
         not for validation against QP and not for generating code.\n    ]]></doc>\n\n\
         <package name=\"SMs\">\n\n<class name=\"{name}\" super=\"QHsm\">\n\n<statechart>\n"
    );
    let mut at = 0;
    while at < rows.len() {
        let row = &rows[at];
        if row.kind == Kind::State {
            let above = if row.parent.is_empty() {
                String::new()
            } else {
                format!(" super=\"{}\"", row.parent)
            };
            out.push_str(&format!("\n<state name=\"{}\"{above}>\n", row.name));
            at += 1;
            while rows.get(at).is_some_and(|r| r.kind != Kind::State) {
                at = item(&mut out, rows, at);
            }
            out.push_str("</state>\n");
        } else {
            // The machine's initial transition.
            at = item(&mut out, rows, at);
        }
    }
    out.push_str("</statechart>\n</class>\n</package>\n\n</model>\n");
    out
}
